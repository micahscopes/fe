# Portable Sonatina shader control

The first input is a radix-two index permutation. It tests a scalar
part of NTT placement. It does not run the butterfly network or model
the cooperative GPU ABI. Keep the Fe output unchanged through the
shader emitter so that failures at the portable IR boundary are visible.

From this directory, with OUT set to an absolute output directory and
EMIT pointing at Sonatina's emit_scalar_map example, run

```sh
fe build --standalone placement.fe --backend wasm --emit ir,wasm -O 2 --out-dir "$OUT"
"$EMIT" "$OUT/placement.wasm.sona" "$OUT" reverse16
```

In a secure WebGPU context load check-placement.js and call
checkPlacement with the contents of reverse16.wgsl. It checks all
65536 indices against a bit-at-a-time oracle plus an input with high
bits set. A partial final workgroup exercises the runtime array length.
The guard word is outside the bound range. A preserved guard alone
cannot prove that inactive lanes avoided out-of-range accesses.
