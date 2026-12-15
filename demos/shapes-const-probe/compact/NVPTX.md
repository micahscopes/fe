# NVIDIA lowering probe

This standalone LLVM kernel exercises the toolchain and CUDA driver. It does
not lower Fe. One block of 1024 lanes writes full-width products. The host
checks every lane against unsigned 64-bit arithmetic for seven multipliers.

With LLVM 21.1.8, CUDA 13.1 and a 5090, set CUDA to the toolkit directory
and OUT to a local build directory. From this directory run

```sh
llvm-as wide.ll -o "$OUT/wide.bc"
llc -mcpu=sm_90 "$OUT/wide.bc" -o "$OUT/wide.ptx"
"$CUDA/bin/ptxas" -v -arch=sm_120 "$OUT/wide.ptx" -o "$OUT/wide.cubin"
cc -I"$CUDA/include" wide_probe.c -o "$OUT/probe" -ldl
gpu-run --timeout 30 -- "$OUT/probe" "$OUT/wide.cubin"
```

The PTX target and final device target differ deliberately. The probe uses
only instructions available on both. Inspect PTX for mul.wide.u32 and
check the assembler resource report. This test provides no NTT timings.
