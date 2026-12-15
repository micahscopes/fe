// ICICLE v4.0.0, production CUDA backend. See ICICLE.md for the measurement contract.
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <vector>
#include <cuda.h>
#include "icicle/runtime.h"
#include "icicle/ntt.h"
#include "icicle/fields/stark_fields/babybear.h"
#include "icicle/backend/ntt_config.h"

using namespace icicle;
using F = babybear::scalar_t;
using Clock = std::chrono::steady_clock;
#define OK(expr) do { int rc = int(expr); if (rc) { \
  std::fprintf(stderr, "%s failed (%d)\n", #expr, rc); std::exit(1); } } while (0)

static uint32_t power(uint32_t n) {
  constexpr uint64_t p = 2013265921;
  uint64_t x = 31, y = 1;
  for (auto e = (p - 1) / n; e; e >>= 1, x = x*x % p)
    if (e & 1) y = y*x % p;
  return y;
}

static void run(int log_n) {
  using namespace CudaBackendConfig;
  const int n = 1 << log_n;
  const size_t bytes = n * sizeof(F);
  static_assert(sizeof(F) == 4);
  const auto root = power(n);
  ConfigExtension init_ext;
  init_ext.set(CUDA_NTT_FAST_TWIDDLES_MODE, true);
  auto init = default_ntt_init_domain_config();
  init.ext = &init_ext;
  OK(ntt_init_domain(F::from(root), init));
  void *src = nullptr, *dst = nullptr;
  OK(icicle_malloc(&src, bytes));
  OK(icicle_malloc(&dst, bytes));
  CUevent start, end;
  OK(cuEventCreate(&start, CU_EVENT_DEFAULT));
  OK(cuEventCreate(&end, CU_EVENT_DEFAULT));
  std::vector<F> input(n, F::from(1)), output(n);
  for (int round = 0; round <= 10; ++round) {
    input[1] = F::from(round == 0 ? 2 : 1);
    for (int j = 0; j < 3; ++j) {
      const int choice = (j + round) % 3;
      const NttAlgorithm algorithms[] = {Auto, Radix2, MixedRadix};
      const char* names[] = {"auto", "radix2", "mixed"};
      ConfigExtension ext;
      ext.set(CUDA_NTT_ALGORITHM, algorithms[choice]);
      auto cfg = default_ntt_config<F>();
      cfg.ext = &ext;
      cfg.batch_size = 1;
      cfg.ordering = Ordering::kNN;
      cfg.are_inputs_on_device = cfg.are_outputs_on_device = true;
      cfg.is_async = true;
      cfg.stream = nullptr;
      // Poison outside the timer so a missing write cannot reuse a prior answer.
      OK(cuMemsetD32(reinterpret_cast<CUdeviceptr>(dst), 0xdeadbeef, n));
      OK(icicle_device_synchronize());
      const auto t = Clock::now();
      OK(icicle_copy_to_device(src, input.data(), bytes));
      OK(cuEventRecord(start, nullptr));
      OK(ntt(static_cast<const F*>(src), n, NTTDir::kForward, cfg, static_cast<F*>(dst)));
      OK(cuEventRecord(end, nullptr));
      OK(cuEventSynchronize(end));
      OK(icicle_copy_to_host(output.data(), dst, bytes));
      const double elapsed = std::chrono::duration<double, std::milli>(Clock::now()-t).count();
      float ms = 0;
      OK(cuEventElapsedTime(&ms, start, end));
      uint64_t w = round == 0 ? 1 : 0;
      for (int k = 0; k < n; ++k) {
        if (!(output[k] == F::from(uint32_t(w + (k == 0 ? n : 0))))) {
          std::fprintf(stderr, "mismatch %s n=%d round=%d k=%d\n", names[choice], n, round, k);
          std::exit(2);
        }
        w = w * root % 2013265921;
      }
      std::printf("%d %s %d %.6f %.6f\n", n, names[choice], round, ms, elapsed);
    }
  }
  OK(cuEventDestroy(start));
  OK(cuEventDestroy(end));
  OK(icicle_free(src));
  OK(icicle_free(dst));
  OK(ntt_release_domain<F>());
}

int main() {
  OK(cuInit(0));
  OK(icicle_load_backend_from_env_or_default());
  OK(icicle_set_device(Device{"CUDA", 0}));
  // Force lazy context creation before querying the active CUDA device.
  void* probe = nullptr;
  OK(icicle_malloc(&probe, sizeof(F)));
  OK(icicle_free(probe));
  CUdevice device;
  OK(cuCtxGetDevice(&device));
  char name[256];
  OK(cuDeviceGetName(name, sizeof(name), device));
  int driver;
  OK(cuDriverGetVersion(&driver));
  std::fprintf(stderr, "GPU %s, driver API %d\n", name, driver);
  for (int d : {16, 18, 20, 22}) run(d);
}
