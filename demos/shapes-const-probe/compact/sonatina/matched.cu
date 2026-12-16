// One CUDA runtime, stream and timing protocol for generated cubins and sppark.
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
constexpr unsigned N = 65536, Slots = 64;
constexpr uint64_t P = 2013265921;
static_assert(sizeof(fr_t) == sizeof(uint32_t));

Words read_words(const std::string &path, unsigned rows) {
  Words result(N * rows);
  if (!std::ifstream(path, std::ios::binary)
           .read(reinterpret_cast<char *>(result.data()), result.size() * 4))
    throw std::runtime_error(path);
  return result;
}

struct Pass {
  cudaLibrary_t lib;
  cudaKernel_t kernel;
  unsigned start, width;
  void launch(cudaStream_t stream, uint32_t *src, uint32_t *dst,
              uint32_t *params) const {
    auto table = params + start * N;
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

  void load(const std::string &root, const std::string &dir) {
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
      pass.width = width;
      auto path = root + "/cuda-" + std::to_string(start) + "-" +
                  std::to_string(width) + "-" + std::to_string(mask) + ".cubin";
      CUDA_OK(cudaLibraryLoadFromFile(&pass.lib, path.c_str(), nullptr, nullptr,
                                      0, nullptr, nullptr, 0));
      CUDA_OK(cudaLibraryGetKernel(&pass.kernel, pass.lib, "pair_pass"));
      passes.push_back(pass);
      depth += width;
    }
    if (depth != 16 || passes.size() != 2)
      throw std::runtime_error("expected two passes");
    auto table = read_words(dir + "/params", 16);
    CUDA_OK(cudaMalloc(&params, table.size() * 4));
    CUDA_OK(cudaMemcpy(params, table.data(), table.size() * 4,
                       cudaMemcpyHostToDevice));
  }

  void run(const gpu_t &gpu, uint32_t *row, uint32_t *scratch) const {
    if (passes.empty()) {
      NTT::Base_dev_ptr(gpu, reinterpret_cast<fr_t *>(row), 16,
                        NTT::InputOutputOrder::NN, NTT::Direction::forward,
                        NTT::Type::standard);
    } else {
      // Both implementations leave the spectrum in the original row.
      passes[0].launch(gpu, row, scratch, params);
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
  if (argc != 2)
    throw std::runtime_error("expected CUBIN_DIR with vk fixtures");
  const std::string root = argv[1];
  const auto &gpu = select_gpu();
  cudaStream_t stream = gpu;
  cudaDeviceProp props;
  CUDA_OK(cudaGetDeviceProperties(&props, gpu.cid()));
  printf("CUDA %s\n", props.name);
  Schedule methods[] = {{"sppark"}, {"grid@measured"}, {"axes@measured"}};
  Words inputs[3], expected[3];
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
  CUDA_OK(cudaMalloc(&scratch, N * 4));
  cudaEvent_t begin, end;
  CUDA_OK(cudaEventCreate(&begin));
  CUDA_OK(cudaEventCreate(&end));
  std::vector<Trial> trials;
  for (auto &m : methods) {
    CUDA_OK(cudaMemcpyAsync(rows, batch[0].data(), N * 4,
                            cudaMemcpyHostToDevice, stream));
    m.run(gpu, rows, scratch);
    CUDA_OK(cudaStreamSynchronize(stream));
    for (unsigned count : {1u, 2u, 8u, 64u}) {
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
  // 24 measured rounds balance all positions and the three fixture rotations.
  for (unsigned round = 0; round < 27; round++) {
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
  for (auto &t : trials)
    if (t.graph)
      CUDA_OK(cudaGraphExecDestroy(t.graph));
  for (auto &m : methods) {
    for (auto &p : m.passes)
      CUDA_OK(cudaLibraryUnload(p.lib));
    if (m.params)
      CUDA_OK(cudaFree(m.params));
  }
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
