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

## Record-valued field test

The second control applies a Montgomery twiddle and calls the shared
structure Pair FFT at the order-two root. It uses the same BabyBear31
and LimbMul32 as the compact NTT. Fe's Wasm export interface requires
scalar arguments here. The component export keeps the record function
reachable, and inline(never) keeps its signature available at O2.
EMIT_RECORD is the Sonatina emit_record_map example.

```sh
fe build butterfly --backend wasm --emit ir,wasm -O 2 --out-dir "$OUT"
node --input-type=module - "$OUT" <<'JS'
import {readFileSync} from 'node:fs'
import {checkWasm} from './check-butterfly.mjs'
console.log(await checkWasm(readFileSync(process.argv[2]+'/sona_butterfly.wasm')))
JS
"$EMIT_RECORD" "$OUT/sona_butterfly.wasm.sona" "$OUT/butterfly.wgsl" nt_pair
```

Use checkGpu from check-butterfly.mjs with the generated WGSL in a
secure WebGPU context. Each backend must match the same 65537 pairs
of exact BigInt results, including all combinations of seven boundary
words and a partial last workgroup. The oracle computes the modular
product using the inverse Montgomery scale independently of limb code.
