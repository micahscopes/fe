# Production CUDA control

Use ICICLE v4.0.0 with its matching CUDA backend and BabyBear library. The benchmark calls ICICLE's public NTT API. It has no Fe kernel and no CPU fallback. Set ICICLE_INCLUDE to the directory containing icicle/ntt.h, ICICLE_LIB to the directory containing the two host libraries, CUDA_INCLUDE to the directory containing cuda.h, and ICICLE_BACKEND_INSTALL_DIR to the backend installation. Build in this directory with OUT pointing to scratch space.

```sh
g++ -O3 -std=c++17 -I"$ICICLE_INCLUDE" -I"$CUDA_INCLUDE" -c icicle.cpp -o "$OUT/icicle.o"
g++ "$OUT/icicle.o" -L"$ICICLE_LIB" -Wl,-rpath,"$ICICLE_LIB" -licicle_device -licicle_field_babybear -lcuda -o "$OUT/icicle-bench"
"$OUT/icicle-bench" > "$OUT/icicle.log"
```

Run on the same device and under the same sharing conditions as resident.rs. Keep stderr and record library versions. Each row contains the element count, requested algorithm, round, device milliseconds and host milliseconds. Auto selects an algorithm internally. Do not infer its selection from time. Use medians of rounds 1 through 10. Compare the fastest verified implementation at each size and publish all choices.

Each size has its own domain with fast twiddles and root 31^((2013265921-1)/n). The workload is one forward natural-to-natural transform of canonical 32-bit BabyBear values. A perturbed warmup tests the entire root sequence before the timed all-ones inputs. Every output is checked before reporting a sample. Reject failed or incomplete runs.

CUDA events bracket the call on the default stream with device pointers. Host elapsed time includes upload, submission, synchronization and download. Vulkan timestamps in resident.rs bracket the first through last passes, including layer updates. Host overhead, guard instrumentation and driver behavior differ. Both paths exclude one-time setup and reference verification. These are full implementation comparisons. Isolate backend costs separately with matched schedules and arithmetic providers.
