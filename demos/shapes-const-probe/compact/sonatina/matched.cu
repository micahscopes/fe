// One CUDA runtime, stream and timing protocol for generated cubins and sppark.
#include "pair-cubin.hpp"
#include <algorithm>
#include <chrono>
#include <cstdio>
#include <fstream>
#include <stdexcept>
#include <string>
#include <vector>
#ifndef BABY_BEAR_CANONICAL
#error "Use the forward BabyBear root derived from 31."
#endif
#include <ff/baby_bear.hpp>
#include <ntt/ntt.cuh>
#include <util/all_gpus.cpp>

using Words = std::vector<uint32_t>;
#ifdef NTT_LARGE
constexpr unsigned Depth = 22, Slots = 1;
constexpr unsigned Counts[] = {1};
#else
constexpr unsigned Depth = 16, Slots = 64;
constexpr unsigned Counts[] = {1, 2, 8, 64};
#endif
constexpr unsigned N = 1u << Depth;
constexpr uint64_t P = 2013265921;
#ifdef NTT_LARGE
#include "large/reference.hpp"
#endif
static_assert(sizeof(fr_t) == sizeof(uint32_t));

Words read_words(const std::string &path, unsigned rows) {
  Words result(N * rows);
  if (!std::ifstream(path, std::ios::binary)
           .read(reinterpret_cast<char *>(result.data()), result.size() * 4))
    throw std::runtime_error(path);
  return result;
}

#ifdef NTT_LARGE
struct Layout {
  unsigned masks[Depth], offsets[Depth + 1] = {};
  Words table;
  uint32_t *device;
  Layout(const std::string &root, bool compact) {
    std::ifstream layout(root + "/layout");
    for (unsigned d = 0; d < Depth; ++d) {
      masks[d] = N - 1;
      if (compact && (!(layout >> masks[d]) || masks[d] >= N))
        throw std::runtime_error("invalid projection");
      offsets[d + 1] = offsets[d] + (1u << __builtin_popcount(masks[d]));
    }
    table.resize(offsets[Depth]);
    std::ifstream file(root + "/params", std::ios::binary);
    if (!file.read(reinterpret_cast<char *>(table.data()), table.size() * 4) ||
        file.peek() != EOF)
      throw std::runtime_error("parameter length mismatch");
    CUDA_OK(cudaMalloc(&device, table.size() * 4));
    CUDA_OK(cudaMemcpy(device, table.data(), table.size() * 4,
                       cudaMemcpyHostToDevice));
  }
  unsigned units(unsigned d) const {
    unsigned length = offsets[d + 1] - offsets[d];
    bool separate = (masks[d] & (N / 2)) != 0;
    if (separate)
      length /= 2;
    auto first = table.begin() + offsets[d];
    auto unit = [&](auto it) {
      return std::all_of(it, it + length, [](uint32_t x) {
        return x == (uint64_t{1} << 32) % P;
      });
    };
    return unit(first) | (unsigned(unit(first + (separate ? length : 0))) << 1);
  }
};
#endif

struct Pass {
  cudaLibrary_t lib;
  cudaKernel_t kernel;
  unsigned start, width, offset;
  void launch(cudaStream_t stream, uint32_t *src, uint32_t *dst,
              uint32_t *params) const {
    auto table = params + offset;
    void *args[] = {&src, &dst, &table};
    CUDA_OK(cudaLaunchKernel(kernel, N >> width,
                             std::min(256u, 1u << (width - 1)), args, 0,
                             stream));
  }
};

struct Schedule {
  std::string name;
  std::vector<Pass> passes;
  uint32_t *params = nullptr;

#ifdef NTT_LARGE
  void load(const std::string &root, std::istream &plan, const Layout &layout) {
    params = layout.device;
    unsigned depth = 0;
    std::vector<unsigned> widths;
    while (depth < Depth) {
      unsigned start, width, mask;
      std::string file;
      if (!(plan >> start >> width >> mask >> file) || start != depth ||
          width < 7 || width > 11 || width > Depth - start ||
          layout.offsets[start + width] - layout.offsets[start] > (1u << 25) ||
          file !=
              "large-" + std::to_string(start) + "-" + std::to_string(width))
        throw std::runtime_error("invalid region");
      unsigned actual = 0;
      for (unsigned j = 0; j < width; j++)
        actual |= layout.units(start + j) << (2 * j);
      if (actual != mask)
        throw std::runtime_error("identity mismatch");
      Pass pass{};
      pass.start = start;
      pass.offset = layout.offsets[start];
      pass.width = width;
      auto path = root + "/" + file + ".cubin";
      CUDA_OK(cudaLibraryLoadFromFile(&pass.lib, path.c_str(), nullptr, nullptr,
                                      0, nullptr, nullptr, 0));
      CUDA_OK(cudaLibraryGetKernel(&pass.kernel, pass.lib, "pair_pass"));
      passes.push_back(pass);
      widths.push_back(width);
      depth += width;
    }
    for (unsigned i = 0; i < widths.size(); i++) {
      if (i && widths.size() == 2)
        name += "+";
      name += std::to_string(widths[i]);
    }
  }
#else
  void load(const std::string &root, const std::string &dir) {
    auto table = read_words(dir + "/params", 16);
    std::ifstream plan(dir + "/plan");
    unsigned depth = 0, start, width, mask;
    std::string kind, file;
    while (plan >> kind >> start >> width >> mask >> file) {
      if (kind != "scheduled")
        continue;
      if (start != depth || width < 1 || width > 11 || depth + width > 16 ||
          mask != (1u << (width - 1)))
        throw std::runtime_error("unexpected cut");
      Pass pass{};
      pass.start = start;
      pass.offset = start * N;
      pass.width = width;
      auto path = pair_cubin(root, start, width, mask, table);
      CUDA_OK(cudaLibraryLoadFromFile(&pass.lib, path.c_str(), nullptr, nullptr,
                                      0, nullptr, nullptr, 0));
      CUDA_OK(cudaLibraryGetKernel(&pass.kernel, pass.lib, "pair_pass"));
      passes.push_back(pass);
      depth += width;
    }
    if (depth != 16 || passes.size() != 2)
      throw std::runtime_error("expected two passes");
    CUDA_OK(cudaMalloc(&params, table.size() * 4));
    CUDA_OK(cudaMemcpy(params, table.data(), table.size() * 4,
                       cudaMemcpyHostToDevice));
  }

#endif
  void run(const gpu_t &gpu, uint32_t *row, uint32_t *scratch) const {
    if (passes.empty()) {
      NTT::Base_dev_ptr(gpu, reinterpret_cast<fr_t *>(row), Depth,
                        NTT::InputOutputOrder::NN, NTT::Direction::forward,
                        NTT::Type::standard);
    } else {
      // Both implementations leave the spectrum in the original row.
      passes[0].launch(gpu, row, scratch, params);
      if (passes.size() == 3) {
        passes[1].launch(gpu, scratch, scratch + N, params);
        passes[2].launch(gpu, scratch + N, row, params);
      } else
        passes[1].launch(gpu, scratch, row, params);
    }
  }
};

struct Trial {
  const Schedule *schedule;
  unsigned count;
  cudaGraphExec_t graph;
};

int main(int argc, char **argv) try {
#ifdef NTT_LARGE
  if (argc != 2 && argc != 3)
    throw std::runtime_error("expected EXPANDED_DIR [COMPACT_DIR] or "
                             "(--selected|--placements|--private) COMPACT_DIR");
  const bool selected = std::string(argv[1]) == "--selected";
  const bool local = std::string(argv[1]) == "--private";
  const bool placed = local || std::string(argv[1]) == "--placements";
  if ((selected || placed) && argc != 3)
    throw std::runtime_error("expected a compact directory");
#else
  if (argc != 2)
    throw std::runtime_error("expected CUBIN_DIR with vk fixtures");
#endif
  const std::string root = argv[1];
  const auto &gpu = select_gpu();
  cudaStream_t stream = gpu;
  cudaDeviceProp props;
  CUDA_OK(cudaGetDeviceProperties(&props, gpu.cid()));
  printf("CUDA %s\n", props.name);
  Words inputs[3], expected[3];
#ifdef NTT_LARGE
  std::vector<Schedule> methods = {{"sppark"}};
  std::vector<uint32_t *> tables;
  for (int arg = (selected || placed) ? 2 : 1; arg < argc; arg++) {
    bool compact = arg == 2;
    std::string dir = argv[arg];
    Layout layout(dir, compact);
    tables.push_back(layout.device);
    if (placed) {
      const std::vector<unsigned> digits =
          local ? std::vector<unsigned>{0, 1, 2, 3, 4, 5}
                : std::vector<unsigned>{0, 1, 2, 3, 5, 11};
      for (unsigned digit : digits) {
        auto label = (local ? "private-" : "low-") + std::to_string(digit);
        auto path = dir + "/" + label;
        std::ifstream control(path + "/selected-plan");
        methods.push_back({label + "-"});
        methods.back().load(path, control, layout);
        if (!(control >> std::ws).eof() || methods.back().passes.size() != 2)
          throw std::runtime_error("invalid placement control");
      }
      continue;
    }
    std::ifstream plan(dir + (selected ? "/selected-plan" : "/plan"));
    unsigned loaded = 0;
    while (plan >> std::ws && !plan.eof()) {
      if (++loaded > (selected ? 1u : 8u))
        throw std::runtime_error("unexpected extra schedule");
      methods.push_back({compact ? "compact-" : ""});
      methods.back().load(dir, plan, layout);
    }
    if (!loaded || !plan.eof())
      throw std::runtime_error("missing or unreadable schedule");
  }
  fixtures(inputs, expected);
#else
  Schedule methods[] = {{"sppark"}, {"grid@measured"}, {"axes@measured"}};
  for (auto &m : methods) {
    if (m.name == "sppark")
      continue;
    auto dir = root + "/vk/" + m.name;
    m.load(root, dir);
    for (unsigned v = 0; v < 3; v++) {
      auto xs = read_words(dir + "/input" + std::to_string(v), 1);
      auto ys = read_words(dir + "/cuts" + std::to_string(v), 16);
      ys.erase(ys.begin(), ys.end() - N);
      if (!inputs[v].empty() && (xs != inputs[v] || ys != expected[v]))
        throw std::runtime_error("unmatched fixture");
      inputs[v] = xs;
      expected[v] = ys;
    }
  }
#endif
  // NTT(k*x) = k*NTT(x). Slot zero always uses the original fixture.
  Words batch[3], answer[3], result(N * Slots);
  for (unsigned v = 0; v < 3; v++) {
    batch[v].resize(N * Slots);
    answer[v].resize(N * Slots);
    for (unsigned s = 0; s < Slots; s++) {
      unsigned i = (v + s) % 3;
      uint64_t k = s + 1;
      for (unsigned j = 0; j < N; j++) {
        batch[v][s * N + j] = k * inputs[i][j] % P;
        answer[v][s * N + j] = k * expected[i][j] % P;
      }
    }
  }
  for (auto &b : batch)
    CUDA_OK(cudaHostRegister(b.data(), b.size() * 4, cudaHostRegisterDefault));
  CUDA_OK(cudaHostRegister(result.data(), result.size() * 4,
                           cudaHostRegisterDefault));
  uint32_t *rows, *scratch;
  CUDA_OK(cudaMalloc(&rows, N * Slots * 4));
  CUDA_OK(cudaMalloc(&scratch, N * 4 * (Depth == 22 ? 2 : 1)));
  cudaEvent_t begin, end;
  CUDA_OK(cudaEventCreate(&begin));
  CUDA_OK(cudaEventCreate(&end));
  std::vector<Trial> trials;
  for (auto &m : methods) {
    CUDA_OK(cudaMemcpyAsync(rows, batch[0].data(), N * 4,
                            cudaMemcpyHostToDevice, stream));
    m.run(gpu, rows, scratch);
    CUDA_OK(cudaStreamSynchronize(stream));
    for (unsigned count : Counts) {
      cudaGraph_t graph;
      cudaGraphExec_t exec;
      CUDA_OK(cudaStreamBeginCapture(stream, cudaStreamCaptureModeThreadLocal));
      for (unsigned i = 0; i < count; i++)
        m.run(gpu, rows + i * N, scratch);
      CUDA_OK(cudaStreamEndCapture(stream, &graph));
      size_t nodes = 0;
      CUDA_OK(cudaGraphGetNodes(graph, nullptr, &nodes));
      printf("nodes %s %u %zu\n", m.name.c_str(), count, nodes);
      CUDA_OK(cudaGraphInstantiate(&exec, graph, 0));
      CUDA_OK(cudaGraphDestroy(graph));
      trials.push_back({&m, count, nullptr});
      trials.push_back({&m, count, exec});
    }
  }
  // Balance all trial positions and the three fixture rotations.
  const unsigned rounds = trials.size() == 14   ? 42
                          : trials.size() == 16 ? 48
                                                : 24;
  for (unsigned round = 0; round < 3 + rounds; round++) {
    unsigned v = round % 3;
    for (unsigned j = 0; j < trials.size(); j++) {
      // Balanced Latin square also balances immediate predecessors.
      unsigned offset = j % 2 ? (j + 1) / 2 : trials.size() - j / 2;
      auto t = trials[(round + offset) % trials.size()];
      size_t bytes = t.count * N * 4;
      // Separate the synchronized resident interval from the uninterrupted
      // upload -> compute -> readback path. Check both before recording.
      unsigned long long gpu_ns = 0, host_ns = 0;
      for (unsigned sample = 0; sample < 2; sample++) {
        const bool resident = (sample + round) % 2 == 0;
        auto start = std::chrono::steady_clock::now();
        CUDA_OK(cudaMemcpyAsync(rows, batch[v].data(), bytes,
                                cudaMemcpyHostToDevice, stream));
        if (resident) {
          CUDA_OK(cudaStreamSynchronize(stream));
          CUDA_OK(cudaEventRecord(begin, stream));
        }
        if (t.graph) {
          CUDA_OK(cudaGraphLaunch(t.graph, stream));
        } else {
          for (unsigned i = 0; i < t.count; i++)
            t.schedule->run(gpu, rows + i * N, scratch);
        }
        if (resident)
          CUDA_OK(cudaEventRecord(end, stream));
        CUDA_OK(cudaMemcpyAsync(result.data(), rows, bytes,
                                cudaMemcpyDeviceToHost, stream));
        CUDA_OK(cudaStreamSynchronize(stream));
        auto elapsed = std::chrono::steady_clock::now() - start;
        if (resident) {
          float ms;
          CUDA_OK(cudaEventElapsedTime(&ms, begin, end));
          gpu_ns = (unsigned long long)(ms * 1e6 + 0.5);
        } else
          host_ns =
              std::chrono::duration_cast<std::chrono::nanoseconds>(elapsed)
                  .count();
        auto mismatch = std::mismatch(
            result.begin(), result.begin() + t.count * N, answer[v].begin());
        if (mismatch.first != result.begin() + t.count * N) {
          auto at = mismatch.first - result.begin();
          fprintf(stderr,
                  "%s count=%u round=%u row=%zu word=%zu got=%u want=%u\n",
                  t.schedule->name.c_str(), t.count, round, size_t(at / N),
                  size_t(at % N), *mismatch.first, *mismatch.second);
          return 2;
        }
      }
      if (round >= 3)
        printf("batch %s %s %u %u %u %llu %llu\n", t.schedule->name.c_str(),
               t.graph ? "graph" : "direct", t.count, round - 3, v, gpu_ns,
               host_ns);
    }
  }
#ifdef NTT_LARGE
  // Keep the event at the shared cut out of all matched samples.
  if (placed) {
    cudaEvent_t cut;
    CUDA_OK(cudaEventCreate(&cut));
    const unsigned count = methods.size() - 1;
    for (unsigned r = 0; r < 39; ++r) {
      unsigned v = r % 3;
      for (unsigned j = 0; j < count; ++j) {
        unsigned delta = j % 2 ? (j + 1) / 2 : count - j / 2;
        auto &m = methods[1 + (r + delta) % count];
        CUDA_OK(cudaMemcpyAsync(rows, batch[v].data(), N * 4,
                                cudaMemcpyHostToDevice, stream));
        CUDA_OK(cudaStreamSynchronize(stream));
        CUDA_OK(cudaEventRecord(begin, stream));
        m.passes[0].launch(stream, rows, scratch, m.params);
        CUDA_OK(cudaEventRecord(cut, stream));
        m.passes[1].launch(stream, scratch, rows, m.params);
        CUDA_OK(cudaEventRecord(end, stream));
        CUDA_OK(cudaMemcpyAsync(result.data(), rows, N * 4,
                                cudaMemcpyDeviceToHost, stream));
        CUDA_OK(cudaStreamSynchronize(stream));
        if (result != answer[v])
          throw std::runtime_error("placement mismatch");
        float first, second;
        CUDA_OK(cudaEventElapsedTime(&first, begin, cut));
        CUDA_OK(cudaEventElapsedTime(&second, cut, end));
        if (r >= 3)
          fprintf(stderr, "pass %s %u %.3f %.3f\n", m.name.c_str(), r - 3,
                  1000 * first, 1000 * second);
      }
    }
    CUDA_OK(cudaEventDestroy(cut));
  }
#endif
  for (auto &t : trials)
    if (t.graph)
      CUDA_OK(cudaGraphExecDestroy(t.graph));
  for (auto &m : methods) {
    for (auto &p : m.passes)
      CUDA_OK(cudaLibraryUnload(p.lib));
#ifndef NTT_LARGE
    if (m.params)
      CUDA_OK(cudaFree(m.params));
#endif
  }
#ifdef NTT_LARGE
  for (auto table : tables)
    CUDA_OK(cudaFree(table));
#endif
  CUDA_OK(cudaEventDestroy(begin));
  CUDA_OK(cudaEventDestroy(end));
  CUDA_OK(cudaHostUnregister(result.data()));
  for (auto &b : batch)
    CUDA_OK(cudaHostUnregister(b.data()));
  CUDA_OK(cudaFree(scratch));
  CUDA_OK(cudaFree(rows));
  return 0;
} catch (const std::exception &e) {
  fprintf(stderr, "%s\n", e.what());
  return 1;
}
