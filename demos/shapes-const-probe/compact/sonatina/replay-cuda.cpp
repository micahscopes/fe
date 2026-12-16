// CUDA driver replay of generated cubins using the Vulkan fixture files.
#include <algorithm>
#include <bit>
#include <chrono>
#include <cstdint>
#include <cuda.h>
#include <dlfcn.h>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <stdexcept>
#include <string>
#include <vector>
using namespace std;
using filesystem::path;
constexpr unsigned N = 65536, ROW = N * sizeof(uint32_t);
using Words = vector<uint32_t>;

Words read_words(path file, size_t rows) {
  Words v(N * rows);
  if (!ifstream(file, ios::binary)
           .read(reinterpret_cast<char *>(v.data()), v.size() * 4))
    throw runtime_error(file.string());
  return v;
}

#define LOAD(fn)                                                               \
  auto f_##fn = reinterpret_cast<decltype(&fn)>(dlsym(lib, #fn));              \
  if (!f_##fn)                                                                 \
  throw runtime_error(#fn)
#define CHECK(fn, ...)                                                         \
  do {                                                                         \
    CUresult rc = f_##fn(__VA_ARGS__);                                         \
    if (rc != CUDA_SUCCESS)                                                    \
      throw runtime_error(string(#fn) + " failed " + to_string(rc));           \
  } while (0)

struct Pass {
  unsigned start, width, mask;
  CUmodule module;
  CUfunction kernel;
  CUdeviceptr output;
  size_t rows() const { return popcount(mask); }
};

// Exercise both subtraction thresholds without changing the expected residues.
void lift_residues(Words &words) {
  constexpr uint64_t prime = 2013265921;
  for (size_t i = 0; i < words.size(); ++i) {
    uint64_t x = words[i];
    if (x >= prime)
      throw runtime_error("expected canonical residues");
    if (i % 3)
      x += prime;
    if (i % 3 == 2 && x + prime <= UINT32_MAX)
      x += prime;
    words[i] = x;
  }
}

int main(int argc, char **argv) try {
  const bool lift = argc > 2 && string(argv[2]) == "--lift";
  const bool resident = argc > 2 && string(argv[2]) == "--resident";
  const int first = 2 + (lift || resident);
  if (argc <= first)
    throw runtime_error(
        "expected CUBIN_DIR [--lift|--resident] FIXTURE_DIR...");
  auto lib = dlopen("libcuda.so.1", RTLD_NOW);
  if (!lib)
    throw runtime_error(dlerror());
  LOAD(cuInit);
  LOAD(cuDeviceGet);
  LOAD(cuDeviceGetName);
  LOAD(cuDevicePrimaryCtxRetain);
  LOAD(cuDevicePrimaryCtxRelease_v2);
  LOAD(cuCtxSetCurrent);
  LOAD(cuModuleLoad);
  LOAD(cuModuleGetFunction);
  LOAD(cuModuleUnload);
  LOAD(cuMemAlloc_v2);
  LOAD(cuMemFree_v2);
  LOAD(cuMemsetD32_v2);
  LOAD(cuMemcpyHtoD_v2);
  LOAD(cuMemcpyDtoH_v2);
  LOAD(cuLaunchKernel);
  LOAD(cuEventCreate);
  LOAD(cuEventRecord);
  LOAD(cuEventElapsedTime);
  LOAD(cuEventDestroy_v2);
  CUdevice device;
  CUcontext ctx;
  char name[256];
  CHECK(cuInit, 0);
  CHECK(cuDeviceGet, &device, 0);
  CHECK(cuDeviceGetName, name, sizeof name, device);
  cout << "CUDA " << name << '\n';
  CHECK(cuDevicePrimaryCtxRetain, &ctx, device);
  CHECK(cuCtxSetCurrent, ctx);
  CUevent begin, end;
  CHECK(cuEventCreate, &begin, 0);
  CHECK(cuEventCreate, &end, 0);
  CUdeviceptr input, params;
  CHECK(cuMemAlloc_v2, &input, ROW);
  CHECK(cuMemAlloc_v2, &params, 16 * ROW);
  for (int arg = first; arg < argc; arg++) {
    const path dir = argv[arg];
    const string key = dir.filename().string();
    auto factors = read_words(dir / "params", 16);
    if (lift)
      lift_residues(factors);
    CHECK(cuMemcpyHtoD_v2, params, factors.data(), 16 * ROW);
    vector<Words> inputs, expected;
    for (int i = 0; i < 3; i++) {
      inputs.push_back(read_words(dir / ("input" + to_string(i)), 1));
      if (lift)
        lift_residues(inputs.back());
      expected.push_back(read_words(dir / ("cuts" + to_string(i)), 16));
    }
    Words result(16 * N + 1);
    for (bool trace : {true, false}) {
      const string mode = trace ? "trace" : "scheduled";
      ifstream plan(dir / "plan");
      vector<Pass> passes;
      unsigned depth = 0;
      string kind, file;
      Pass p{};
      while (plan >> kind >> p.start >> p.width >> p.mask >> file) {
        if (kind != mode)
          continue;
        if (p.start != depth || p.width < 1 || p.width > 11 ||
            p.start + p.width > 16 || (p.mask >> (p.width - 1)) != 1 ||
            (trace && p.mask != (1u << p.width) - 1))
          throw runtime_error("bad region");
        const auto cubin = path(argv[1]) / ("cuda-" + to_string(depth) + "-" +
                                            to_string(p.width) + "-" +
                                            to_string(p.mask) + ".cubin");
        CHECK(cuModuleLoad, &p.module, cubin.c_str());
        CHECK(cuModuleGetFunction, &p.kernel, p.module, "pair_pass");
        CHECK(cuMemAlloc_v2, &p.output, p.rows() * ROW + 4);
        passes.push_back(p);
        depth += p.width;
      }
      if (depth != 16)
        throw runtime_error("incomplete schedule");
      auto launch = [&](CUstream stream, bool verify) {
        CUdeviceptr source = input;
        for (auto &pass : passes) {
          auto table = params + pass.start * ROW;
          void *args[] = {&source, &pass.output, &table};
          unsigned lanes = min(256u, 1u << (pass.width - 1));
          CHECK(cuLaunchKernel, pass.kernel, (N >> pass.width) + verify, 1, 1,
                lanes, 1, 1, 0, stream, args, nullptr);
          source = pass.output + (pass.rows() - 1) * ROW;
        }
        return source;
      };
      for (int round = 0; round < (trace || lift || resident ? 3 : 24);
           round++) {
        bool verify = round < 3;
        const auto &xs = inputs[round % 3], &want = expected[round % 3];
        if (verify)
          for (auto &pass : passes)
            CHECK(cuMemsetD32_v2, pass.output, 0xffffffff, pass.rows() * N + 1);
        auto start = chrono::steady_clock::now();
        CHECK(cuMemcpyHtoD_v2, input, xs.data(), ROW);
        CHECK(cuEventRecord, begin, nullptr);
        auto source = launch(nullptr, verify);
        CHECK(cuEventRecord, end, nullptr);
        CHECK(cuMemcpyDtoH_v2, result.data(), source, ROW);
        auto elapsed = chrono::steady_clock::now() - start;
        float ms;
        CHECK(cuEventElapsedTime, &ms, begin, end);
        if (!equal(result.begin(), result.begin() + N, want.begin() + 15 * N))
          throw runtime_error(key + " final spectrum mismatch in round " +
                              to_string(round));
        if (verify) {
          unsigned checked = 0;
          for (auto &pass : passes) {
            CHECK(cuMemcpyDtoH_v2, result.data(), pass.output,
                  pass.rows() * ROW + 4);
            if (result[pass.rows() * N] != 0xffffffff)
              throw runtime_error("output guard changed");
            size_t slot = 0;
            for (unsigned i = 0; i < pass.width; i++)
              if (pass.mask & (1u << i)) {
                for (unsigned j = 0; j < N; j++, slot++)
                  if (result[slot] != want[(pass.start + i) * N + j])
                    throw runtime_error(key + " layer " +
                                        to_string(pass.start + i + 1) +
                                        " word " + to_string(j));
                checked += N;
              }
          }
          cout << "verified " << key << ' ' << mode << ' ' << round << ' '
               << checked << '\n';
        } else {
          cout << "ns " << key << ' ' << round - 3 << ' '
               << uint64_t(ms * 1e6 + 0.5) << ' '
               << chrono::duration_cast<chrono::nanoseconds>(elapsed).count()
               << '\n';
        }
      }
      if (resident && !trace) {
        LOAD(cuStreamCreate);
        LOAD(cuStreamDestroy_v2);
        LOAD(cuStreamBeginCapture_v2);
        LOAD(cuStreamEndCapture);
        LOAD(cuGraphInstantiateWithFlags);
        LOAD(cuGraphLaunch);
        LOAD(cuGraphExecDestroy);
        LOAD(cuGraphDestroy);
        LOAD(cuEventSynchronize);
        LOAD(cuCtxSynchronize);
        CUstream stream;
        CHECK(cuStreamCreate, &stream, CU_STREAM_NON_BLOCKING);
        struct Trial {
          unsigned count;
          CUgraphExec graph;
        };
        vector<Trial> trials;
        const auto &last = passes.back();
        auto finalRow = last.output + (last.rows() - 1) * ROW;
        for (unsigned count : {1u, 2u, 8u, 64u}) {
          CUgraph graph;
          CUgraphExec exec;
          CHECK(cuStreamBeginCapture_v2, stream,
                CU_STREAM_CAPTURE_MODE_THREAD_LOCAL);
          for (unsigned i = 0; i < count; ++i)
            launch(stream, false);
          CHECK(cuStreamEndCapture, stream, &graph);
          CHECK(cuGraphInstantiateWithFlags, &exec, graph, 0);
          CHECK(cuGraphDestroy, graph);
          trials.push_back({count, nullptr});
          trials.push_back({count, exec});
        }
        // Rotate the variant order and the three input vectors independently.
        for (unsigned round = 0; round < 36; ++round) {
          for (unsigned j = 0; j < trials.size(); ++j) {
            auto [count, graph] = trials[(round + j) % trials.size()];
            const unsigned index = round % 3;
            CHECK(cuMemcpyHtoD_v2, input, inputs[index].data(), ROW);
            CHECK(cuMemsetD32_v2, finalRow, 0xffffffff, N);
            CHECK(cuCtxSynchronize);
            CHECK(cuEventRecord, begin, stream);
            if (graph) {
              CHECK(cuGraphLaunch, graph, stream);
            } else {
              for (unsigned i = 0; i < count; ++i)
                launch(stream, false);
            }
            CHECK(cuEventRecord, end, stream);
            CHECK(cuEventSynchronize, end);
            float ms;
            CHECK(cuEventElapsedTime, &ms, begin, end);
            CHECK(cuMemcpyDtoH_v2, result.data(), finalRow, ROW);
            if (!equal(result.begin(), result.begin() + N,
                       expected[index].begin() + 15 * N))
              throw runtime_error(key + " resident spectrum mismatch");
            if (round >= 4)
              cout << "resident " << key << ' ' << (graph ? "graph" : "direct")
                   << ' ' << count << ' ' << round - 4 << ' ' << index << ' '
                   << uint64_t(ms * 1e6 + 0.5) << '\n';
          }
        }
        for (auto trial : trials)
          if (trial.graph)
            CHECK(cuGraphExecDestroy, trial.graph);
        CHECK(cuStreamDestroy_v2, stream);
      }
      for (auto &pass : passes) {
        CHECK(cuMemFree_v2, pass.output);
        CHECK(cuModuleUnload, pass.module);
      }
    }
  }
  CHECK(cuMemFree_v2, input);
  CHECK(cuMemFree_v2, params);
  CHECK(cuEventDestroy_v2, begin);
  CHECK(cuEventDestroy_v2, end);
  CHECK(cuDevicePrimaryCtxRelease_v2, device);
  return 0;
} catch (const exception &e) {
  cerr << e.what() << '\n';
  return 1;
}
