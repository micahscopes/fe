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

## Offline CUDA control

The alternative fixture sppark.cu calls the [RISC Zero fork of sppark](https://github.com/risc0/risc0-sppark/tree/9cd5cbd310433665a9e8c26837355cb41ca88b06) at the linked revision. Set SPPARK to its root. This uses the same Base_dev_ptr interface as [the prover integration](https://github.com/risc0/risc0/blob/6b4b78dca096e7689b38faebec56f19c48afdf29/risc0/sys/kernels/zkp/cuda/supra/ntt.cu) with NN order to match Fe, including the permutation. It measures the library in isolation. The benchmark does not run the full prover.

```sh
nvcc -std=c++17 -arch=sm_120 -O3 -DFEATURE_BABY_BEAR -DBABY_BEAR_CANONICAL -I"$SPPARK" sppark.cu -o "$OUT/sppark-bench"
gpu-run -- "$OUT/sppark-bench" > "$OUT/sppark.log"
```

The CUDA timer uses beginning and ending events on the same stream as the in-place transform. Host timing starts before upload and ends after synchronized download. Input and output are raw canonical words. The linear map with Montgomery twiddles preserves this scale. Every coefficient of a dense warmup spectrum is checked against independently computed powers of 31 before the ten measured all-ones inputs. Ignore round zero, which includes first-use setup.

For the upstream control use [Supranational sppark](https://github.com/supranational/sppark/tree/08033103c14ff3c742e710b9463dde42acc0f058) at this revision as SPPARK and repeat the same commands. Keep separate logs. Its field definition and BabyBear root table match the fork byte for byte. Its NTT kernel sources differ.
