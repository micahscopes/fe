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

## Full sixteen-point transform

The nt_bush record function uses the library FFT on Bush<2> and the
canonical BabyBear root. Its two operands hold the first and second
eight input words. The result is a record of sixteen natural-order bins.
The scalar frequency export exists solely for the Wasm comparison.

```sh
fe build transform --backend wasm --emit ir,wasm -O 2 --out-dir "$OUT"
node --input-type=module - "$OUT" <<'JS'
import {readFileSync} from 'node:fs'
import {checkWasm} from './check-transform.mjs'
console.log(await checkWasm(readFileSync(process.argv[2]+'/sona_transform.wasm')))
JS
"$EMIT_RECORD" "$OUT/sona_transform.wasm.sona" "$OUT/transform.wgsl" nt_bush
```

The Wasm check compares 4112 bins to direct BigInt sums, including
all impulses, zero, boundary words and 238 dense vectors. The GPU
acceptance check is checkGpu in check-transform.mjs on the same inputs.
The optimized portable IR retains 33 calls to host_revert on this
compiler revision. Shader emission must preserve observable faults or
prove them unreachable. A successful Wasm run alone cannot justify
dropping the calls.

## Ordered faults

The portable IR inventory follows direct calls and counts each static
site once. This diagnostic recognizes the current constant panic
payload pattern. It neither establishes dynamic reachability nor
licenses removing a guard.

```sh
fe build --standalone fault.fe --backend wasm --emit ir,wasm -O 2 --out-dir "$OUT"
node check-fault.mjs "$OUT/fault.wasm"
node fault-inventory.mjs "$OUT/fault.wasm.sona" add_first
node fault-inventory.mjs "$OUT/fault.wasm.sona" index_first
node fault-inventory.mjs "$OUT/sona_transform.wasm.sona" nt_bush
```

The optimized bush helper graph contains 29 arithmetic overflow sites
(0x11) and four array bounds sites (0x32). The four bounds checks
guard accesses to the 16-element input in the container map helper.
For the reduced input 0xffffffff the addition-first function reports
0x11 and the indexing-first function reports 0x32. In the latter
function the successful index check implies the addition fits, and the
optimizer eliminates its overflow branch. Both functions report 0x32
on index four. A shader implementation must preserve the first fault
and leave the output sentinel intact on a failing invocation. A target
without that contract must refuse these entries.

## Portable GPU replay at the synthesis pin

On Chromium WebGPU (AMD RDNA 3) the scalar placement and the optimized
record butterfly each passed 65,537 cases. The latter required unsigned
remainder by a known nonzero constant in the Sonatina target. The same
record emitter refused the optimized nt_bush entry at host_revert,
which has no result. The 16-point Wasm oracle is independent of that
GPU acceptance gate.
