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
"$EMIT_CHECKED" "$OUT/sona_transform.wasm.sona" "$OUT/transform.wgsl" nt_bush
```

The Wasm check compares 4112 bins to direct BigInt sums, including
all impulses, zero, boundary words and 238 dense vectors. The GPU
acceptance check is checkGpu(code, true) in check-transform.mjs on the same inputs.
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

## Initial portable GPU replay at c0af40ff

On Chromium WebGPU (AMD RDNA 3) the scalar placement and the optimized
record butterfly each passed 65,537 cases. The latter required unsigned
remainder by a known nonzero constant in the Sonatina target. The same
record emitter refused the optimized nt_bush entry at host_revert,
which has no result. The 16-point Wasm oracle is independent of that
GPU acceptance gate.

## Checked maps and storage reductions

Run from this directory using one output directory for the fault,
butterfly and transform builds above. The two extra standalone inputs
isolate fault propagation across helpers and the storage requirements
of the transform.

```sh
for file in ordered objects; do
    fe build --standalone "$file.fe" --backend wasm --emit ir,wasm -O 2 --out-dir "$OUT"
done
node check-portable.mjs "$OUT"
node fault-inventory.mjs "$OUT/ordered.wasm.sona" checked_pair
for entry in borrowed_pair loop_pair unrolled_pair; do
    node fault-inventory.mjs "$OUT/objects.wasm.sona" "$entry"
done
"$EMIT_RECORD" "$OUT/objects.wasm.sona" "$OUT/unrolled_pair.wgsl" unrolled_pair
node browser-map.mjs unrolled_pair "$OUT/unrolled_pair.wgsl" > "$OUT/unrolled.js"
node browser-map.mjs nt_pair "$OUT/butterfly.wgsl" > "$OUT/butterfly.js"
```

Call each printed async function in a secure Chromium WebGPU context.
The functions include the generated WebIDL host from ../gpu-host.js.
When importing the checks directly in a browser, load that file as a
classic script first. The adapter exercises the same generated buffer,
pipeline, queue and readback calls as the preview.

At Sonatina c0af40ff the two successful GPU controls matched 1,025
unrolled pairs and 65,537 butterflies on AMD RDNA 3. The output binding
has an extra record filled with distinct sentinels. The partial last
workgroup must leave that record unchanged. Two other entries supplied
to the same record emitter isolated separate refusals.

| Entry | Optimized portable IR | Result at c0af40ff |
| --- | --- | --- |
| borrowed_pair | noalias nocapture readonly object reference to read_pair | Refused as a mutable object reference |
| loop_pair | Allocation followed by whole-object store in the loop body | Refused outside the entry block |
| unrolled_pair | Same fold with four fixed rounds, allocations in the entry block | Passed |

All three have zero host_revert sites. All three Wasm entries matched
1,025 records each, including every combination of starting lane and
loop count from zero to fifteen. The read-only control selects two
words four positions apart. The loop controls accumulate the same two
streams in order. These tests do not justify lifting allocations whose
references escape or whose initial contents are observed.

For checked shaders use the same browser-map.mjs command with add_first,
index_first, checked_pair or nt_bush and the corresponding checked WGSL.
The acceptance ABI uses width 16 and group zero. Binding zero contains
inputs, binding one holds results and binding two holds one u32 status
per invocation. Success must overwrite a poisoned status with zero.
A failing lane must return the first Fe panic code and preserve every
word of its output record. Both writable bindings expose one extra
record to detect an inactive invocation that writes past the input.

The Wasm reference checks all 36 bytes of each panic payload. Of the
771 inputs across the three ordered-fault cases, 400 fault. For
checked_pair the first helper can overflow on increment, and the second
can index outside the array. The cases include double failure, failure
after a successful first field, and successful neighbors in the same
workgroup. A clean Wasm run establishes the reference only. The GPU
must pass the separate status and output checks.

## Checked 16-point WebGPU replay at Sonatina 05d77859

Build the Sonatina examples emit_checked_map and emit_record_map with
the shader-backend feature. Set EMIT_CHECKED and EMIT_RECORD to their
absolute paths. Build the five Fe inputs above into OUT with the same
compiler. From this directory run

```sh
node replay-maps.mjs "$OUT" "$EMIT_RECORD" "$EMIT_CHECKED" > "$OUT/controls.js"
```

This checks Wasm first, emits eight shaders from the portable IR and
prints one async function. Evaluate and invoke it in a secure Chromium
WebGPU context. It creates a fresh device for each check. The replay
with Fe CLI 5642040af0 on AMD RDNA 3 passed all eight checks.

| Check | Cases | Expected faults |
| --- | ---: | ---: |
| add_first | 257 | 128 |
| index_first | 257 | 128 |
| checked_pair | 257 | 144 |
| borrowed_pair, loop_pair, unrolled_pair | 1,025 each | 0 |
| nt_pair | 65,537 | 0 |
| nt_bush | 257 vectors, 4,112 bins | 0 |

The target now passes a whole function-local object to a helper that
declares readonly and nocapture. A non-entry allocation needs an initial
whole-object store before any other use in the same block. The nested
shape traversal chooses among projections at branch joins. The emitter
copies the selected value only for initialized storage outside loops
whose connected projections and joins have no further writes or escapes.

Each invocation computes an entire Bush<2> transform privately. The
oracle checks natural-order bins against a direct finite Fourier sum.
Cooperative dispatch, barriers and large transforms remain separate
acceptance cases. This run makes no performance claim.

## Cooperative 65,536-point pass replay

The pair function in butterfly/src/lib.fe weights both ports before the
library Pair FFT. Sonatina lowers that Fe function and surrounds it with
a binary network. Each workgroup owns one logical tile, with alternating
workgroup arrays and one barrier after each nonfinal layer. Up to 256
invocations service a tile. For width ten, each invocation computes two
pairs before each exchange. Helpers with a reachable host revert are
refused on this path.

Build Sonatina's emit_pair_pass example with shader-backend and set
EMIT_PASS to its absolute path. Use the Fe compiler and graph export
recorded by the Lean certificate. From this directory with OUT set to
an absolute output directory, run

```sh
fe build butterfly --backend wasm --emit ir,wasm -O 2 --out-dir "$OUT"
fe build .. --backend wasm --emit wasm -O 0 --out-dir "$OUT"
node replay-pass.mjs "$OUT" "$EMIT_PASS" "$OUT/shapes_const_compact.wasm" prefix@exposed > "$OUT/pass.js"
```

Invoke the resulting async function in a secure Chromium WebGPU context.
Repeat with each key in ../verification/orbit-trace.json under setup.
The driver checks both artifact hashes in ../verification/OrbitPaths.lean.
If the graph changes, regenerate and verify the certificate first.

The replay takes layer boundaries and publication requests from the Fe
graph and recorded dispatches. Binding 0 reads the data, binding 1 writes
selected layers in increasing order, and binding 2, when used, reads the parameters
for both ports in global slot order. Each row has 65,536 words. The mask
always includes the final layer. For prefix@exposed the first pass uses
129 to keep layers one and eight. Every pass dispatches an additional
workgroup to exercise the uniform bounds check.

For each of three vectors, trace mode compares all sixteen layers to the
Fe graph interpreted with the Wasm pair. Scheduled mode checks just the
pass outputs and requested snapshots. A separate BigInt transform checks
every final frequency and direct sums check nine selected bins. Each
comparison uses the Montgomery representation at the GPU boundary.

This checks logical schedules with a common physical implementation.
For instance, cached and uncached profiles can emit identical passes.
The diagnostic uploads expanded parameters and groups dispatches in
one compute pass. Each successor reads the final row of its predecessor
directly. The host reads all requested cuts after dispatch. The Lean result covers the mathematical tile model.

## Direct SPIR-V and native Vulkan

Sonatina d923350b compiles the same Naga module to WGSL or SPIR-V 1.3
according to the output extension. The native path uses SPIRV-Tools to
validate the binary for Vulkan 1.1 before passing the unchanged words
through wgpu to Vulkan. Use only the trusted emitter and its fixtures.
The host binds each final row directly as the next input. Intermediate
rows requested by the schedule remain available in the previous buffer.

Use the same compiler, emitter and OUT as above. To regenerate data for
all ten schedules run

```sh
for key in $(node -p "Object.keys(require('../verification/orbit-trace.json').setup).join(' ')"); do
    node replay-pass.mjs "$OUT" "$EMIT_PASS" "$OUT/shapes_const_compact.wasm" "$key" "$OUT/vk" || exit 1
done
```

Build replay-vulkan.rs with Rust 2024, wgpu 29 (std and vulkan), pollster
0.4, ash 0.38 and the SPIRV-Tools C library. WGPU, ASH and POLLSTER name
the built rlibs, DEPS is a rustc response file with -Ldependency paths
to their transitive dependencies and SPV holds libspv.so exporting the
SPIRV-Tools API. Use a matching runtime library path on the GPU host.

```sh
rustc --edition 2024 -O @"$DEPS" --extern ash="$ASH" --extern wgpu="$WGPU" --extern pollster="$POLLSTER" \
    -L "$SPV" -l dylib=spv -C "link-arg=-Wl,-rpath,$SPV" replay-vulkan.rs -o "$OUT/vulkan"
mkdir -p "$LOGS"
gpu-run --timeout 100 "$OUT/vulkan" --poll "$OUT"/vk/* > "$LOGS/sona-vulkan-varied.log"
python3 vulkan-report.py "$LOGS" --varied
```

Without --poll the host blocks on device completion. Active polling
yields between checks and uses additional CPU. The optional --ones
runs the canonical all-ones timing control after the varied checks.

### Matched CUDA control

Set SPPARK to the unpacked upstream 08033103c14ff3c742e710b9463dde42acc0f058
sources. The canonical root flag matters. Without it the default root
for size 65,536 was 1540072241, while the Fe root is 1421947380.
The CUDA comparison harness now requires the flag.

```sh
nvcc -std=c++17 -arch=sm_120 -O3 -DFEATURE_BABY_BEAR -DBABY_BEAR_CANONICAL \
    -I"$SPPARK" ../sppark.cu -o "$OUT/paired-cuda"
bash compare-vulkan.sh "$OUT" "$LOGS"
python3 vulkan-report.py "$LOGS" --paired
```

Both paths read the exact same three input vectors in Montgomery form
and check every natural-order output word for the forward BabyBear NTT.
Each round runs three warmups and 21 timed transforms in each variant.
The four rounds balance backend order and Vulkan schedule order.
Vulkan groups the dispatches in one compute pass. CUDA uses stream events
around the upstream in-place transform. The host interval covers input
upload through mapped output or stream completion. Both exclude setup,
parameter preparation and verification. Vulkan uses separate output
buffers and a resident 4 MiB table. No browser timing is included.

The previous Vulkan pass timestamps (including the 8.384 µs result)
are withdrawn. In wgpu-hal 29.0.4 both timestamp writes target
BOTTOM_OF_PIPE. Adding an execution dependency after the start write
changed timings substantially, and short sequences gave implausible
scaling. The current harness brackets the compute command buffer with
two ALL_COMMANDS execution barriers between encoder timestamps.
It requires TIMESTAMP_QUERY_INSIDE_ENCODERS. This measures an ordered
interval including the barriers and command buffer transitions.
It cannot isolate shader instructions. The report rejects old logs.

### Sonatina CUDA replay

Sonatina 7bc587a8 adds LLVM NVPTX emission for cooperative pair passes.
The same Fe butterfly, validated physical region, schedule and publication
mask feed all three targets. The CUDA path accepts straight-line arithmetic
on unsigned words and records. Only the generated kernel can touch buffers
or synchronize. The C++ driver is a measurement harness.

After preparing the ten Vulkan fixture directories and paired-cuda above,
put LLVM 21.1.8 and CUDA 13.1 tools on PATH and set CUDA_HOME to the toolkit.
This configuration emits PTX for sm_90 and assembles for sm_120.

```sh
node build-cuda.mjs "$OUT" "$EMIT_PASS" "$OUT/vk"
g++ -std=c++20 -O3 -Wall -Wextra -Werror -I"$CUDA_HOME/include" replay-cuda.cpp -ldl -o "$OUT/replay-cuda"
gpu-run --timeout 100 "$OUT/replay-cuda" "$OUT" "$OUT"/vk/*
gpu-run --timeout 100 "$OUT/replay-cuda" "$OUT" --lift "$OUT"/vk/*
bash compare-vulkan.sh "$OUT" "$LOGS" --three-way
python3 vulkan-report.py "$LOGS" --three-way
```

All 34 kernels passed LLVM verification and the PTX launch and barrier
checks. The driver checks the three vectors at every diagnostic cut and
every scheduled publication, with a surplus block and an output guard.
The second invocation adds one or two moduli to selected inputs and
factors where representable, then checks against the unchanged answers.
Every timed transform also checks the final spectrum outside the timer.

Six rounds cover all backend orders. The table gives medians over 126
samples per variant on a shared RTX 5090 (620.70.10). CUDA driver events
bracket the launches. Host time includes synchronous copies in both
directions with the factor table resident. Setup and compilation are
excluded. Host timings varied significantly across rounds.

| Forward BabyBear, 65,536 | GPU µs | Upload through readback µs |
| --- | ---: | ---: |
| Sonatina Vulkan 8 + 8 | 22.464 | 184.101 |
| Sonatina Vulkan 10 + 6 | 22.432 | 166.177 |
| Upstream sppark NN | 9.952 | 136.928 |
| Sonatina CUDA 10 + 6 | 13.728 | 134.883 |
| Sonatina CUDA 8 + 8 | 13.392 | 135.214 |

An experimental replacement for unsigned remainder selected the largest
multiple of d below or equal to x from 0, d, 2d when UINT32_MAX / d = 2.
Run `lean -DautoImplicit=false -DwarningAsError=true Reduction.lean` to
check the arithmetic lemma. It covers the identity and subtraction bounds
only. The two CUDA medians changed by less than 1% in that experiment. The emitter retains LLVM urem.

### Resident replay and command layout

```sh
bash compare-vulkan.sh "$OUT" "$LOGS" --resident
python3 vulkan-report.py "$LOGS" --resident
```

For each sample the host uploads one vector, poisons the final output
and waits for completion before timing. Each repetition starts from the
same input, reuses the same intermediate buffers and overwrites the
same final spectrum. The host checks the last spectrum of every sample.
This measures hot replay throughput. A batch of distinct inputs would
have a different memory footprint.

Four runs balance backend and schedule order. Each rotates eight variants
over the same three vectors, with four warmups and 32 measured rounds.
Counts are 1, 2, 8 and 64. CUDA compares direct stream launches with one
graph containing the entire sequence. Vulkan compares one compute pass
per dispatch with one for all dispatches. Every kernel boundary and
published row remains intact. No shader changes are needed.

| 8 + 8, 128 samples each | µs per transform at 64 | Incremental µs |
| --- | ---: | ---: |
| CUDA stream | 10.319 | 10.221 |
| CUDA graph | 10.008 | 9.910 |
| Vulkan separate passes | 20.553 | 20.432 |
| Vulkan one pass | 11.640 | 11.451 |

The last column is the median paired difference between 64 and 8 replays
divided by 56. This reduces sensitivity to fixed timing costs. Grouping
Vulkan dispatches saves 43% at 64 replays for 8 + 8 and 32% for 10 + 6.
CUDA graph capture saves about 3% for 8 + 8. The sppark control above
uses a different timing protocol and supplies no resident baseline.

### Matched CUDA batches

Use the same upstream sppark checkout, CUDA 13.1, sm_120 cubins and
fixture directories as above. The host needs a supported C++ compiler
(tested with GCC 15.2) and enough pinned memory for 64 MiB of staging.

```sh
nvcc -std=c++17 -arch=sm_120 -O3 -DFEATURE_BABY_BEAR -DBABY_BEAR_CANONICAL \
    -I"$SPPARK" -L"$CUDA_HOME/lib" matched.cu -o "$OUT/matched"
mkdir -p "$LOGS"
for i in 1 2 3 4; do
    gpu-run --timeout 100 "$OUT/matched" "$OUT" > "$LOGS/matched-$i.log" || exit 1
done
python3 matched-report.py "$LOGS"
```

One CUDA runtime loads the generated cubins and calls upstream
`NTT::Base_dev_ptr` on the same nonblocking stream. Each independent
row contains 65,536 BabyBear elements. Both implementations return the
natural-order forward result to that row. Fe writes the first pass to
a reusable scratch row and the second back to the input. The factor
tables stay resident. Each graph contains the whole sequence of rows.
The two kernels per Fe row and three nodes per sppark row run in order.

The harness compares both profiles' fixtures, rotates the three vectors
and multiplies row s by s+1. Linearity gives the expected spectrum by
the same scaling in Montgomery representation. Every output word of
every row is checked for both timed paths. Resident CUDA events start
after a synchronized upload. A separate wall-clock sample times pinned
upload through synchronized readback with no intervening host wait.
Setup, graph capture, verification and fixture generation are excluded.
The report checks the node counts and variant order. Four runs each
have three warmups and 24 measured rounds in a balanced Latin square.

| 64 rows on RTX 5090, median µs per transform | Device | Upload through readback |
| --- | ---: | ---: |
| sppark stream | 8.319 | 43.156 |
| Fe 8 + 8 stream | 11.081 | 45.995 |
| Fe 10 + 6 stream | 11.372 | 46.331 |
| sppark graph | 7.289 | 41.679 |
| Fe 8 + 8 graph | 10.258 | 44.520 |
| Fe 10 + 6 graph | 10.578 | 45.537 |

Across 96 measured batches per row of the table, Fe 8 + 8 graph replay
took 1.407 times the device time and 1.068 times the host time of sppark
graph replay. This gap persists with the submissions captured. Each
batch runs 64 separate transforms in sequence. A kernel with a physical
batch dimension would need a separate measurement.

### Specializing identity factors

Use Sonatina e43359d6 and the graph and butterfly builds above. The graph
certificate was regenerated with Fe 5642040af0. Use separate output
directories for generic and specialized timings. The CUDA hosts look up
matching specialized files first. Keep the generic cubins available in
a deployment that accepts arbitrary tables.

```sh
lean -DautoImplicit=false -DwarningAsError=true UnitPorts.lean
node check-unit-ports.mjs "$OUT" "$OUT/vk"
node build-cuda.mjs "$OUT" "$EMIT_PASS" "$OUT/vk" --units
gpu-run --timeout 100 "$OUT/replay-cuda" "$OUT" "$OUT"/vk/*
gpu-run --timeout 100 "$OUT/replay-cuda" "$OUT" --lift "$OUT"/vk/*
```

Append `--units` to replay-pass.mjs for the corresponding WGSL or SPIR-V
helper sequence. Use the matched CUDA commands above for measurements.

The last slot of each half has both maximal digits. UnitPorts.lean proves
the phase bound and checks the endpoint condition for all sixteen layers.
A zero phase at that endpoint certifies every factor on the port is one.
Fe evaluates this rule once per selected shape. The graph exports two bits
per layer. The builder checks every exponent against that claim and checks
existing CUDA parameter tables. Each cubin name includes the local pattern
when nonzero. The CUDA host recomputes it from the actual residues before
binding. The full table remains resident in this experiment.

The same generic Fe butterfly supplies both specializations. Sonatina
checks one total helper per layer and allows a parameter-free helper when
Fe drops both factors. The ordered list is fixed before code generation.
The mathematical certificate covers the graph. The compiler and hardware
are tested separately. In the 8 + 8 PTX the two passes together have 26
global load instructions, down from 36.

Four runs per variant alternated generic-first and specialized-first
in ABBA order with the same matched executable and fixtures. At 64 rows,
8 + 8 CUDA Graphs dropped from 10.225 to 8.234 µs per transform. The
respective sppark controls were 7.289 and 7.286 µs. Warm host times in
the specialized run were 39.443 µs for Fe and 38.434 µs for sppark.
These measurements include neither compilation nor parameter validation.

### WebGPU identity replay

To regenerate pass-host.js, follow the WebIDL catalog README to produce
batch.tsv. In that same catalog output directory run

```sh
LC_ALL=C ./catalog --surface GPUDeviceDescriptor,GPUQuerySetDescriptor,GPUComputePassDescriptor,GPUComputePassTimestampWrites idl/*.idl > extra.tsv
cat batch.tsv extra.tsv > all.tsv
node "$SRC/preview-host.mjs" "$COMPACT/sonatina/check-pass.js" pass-host.js all.tsv 39
cmp pass-host.js "$COMPACT/sonatina/pass-host.js"
```

Append `--units` to replay-pass.mjs for specialization. For grid@measured
and axes@measured append `--bench` last to collect WebGPU timestamps.
Record the JSON results of the async function in LOGS. Use
web-units-KEY.json for untimed profiles and web-RUN-VARIANT-KEY.json for
timed profiles. Alternate grid-first and axes-first over runs 1 through 4.
Run units first on 1 and 4 and generic first on 2 and 3.
Run `python3 browser-report.py "$LOGS"` to check the complete set.

On AMD RDNA 3 Chromium all ten specialized profiles passed. At 32
replays per sample the median device µs per transform fell from 574.249
to 431.309 for 8 + 8 and from 327.386 to 229.221 for 10 + 6. The
specialized 10 + 6 single-transform median was 235.261 µs on device
and 3.6 ms from upload to mapping. Each count has 48 measured samples.
Repeated dispatches share a single input and one readback. The last
spectrum is checked for each sample. Timing excludes setup and validation.

### 4,194,304-point Sonatina CUDA comparison

From this directory, use a separate OUT and LOGS with the compiler,
Sonatina emitter, LLVM, CUDA and sppark versions above. The shared card
ran out of memory at initialization. The complete runs used exclusive
access for every variant.

```sh
mkdir -p "$OUT" "$LOGS"
fe build large --backend wasm --emit wasm -O 2 --out-dir "$OUT"
fe build butterfly --backend wasm --emit ir,wasm -O 2 --out-dir "$OUT"
node large/build.mjs "$OUT" "$EMIT_PASS"
nvcc -std=c++17 -arch=sm_120 -O3 -DFEATURE_BABY_BEAR -DBABY_BEAR_CANONICAL -DNTT_LARGE \
    -I"$SPPARK" -L"$CUDA_HOME/lib" matched.cu -o "$OUT/matched"
for i in 1 2 3 4; do
    gpu-run --exclusive --timeout 100 "$OUT/matched" "$OUT" > "$LOGS/matched-$i.log" || exit 1
done
python3 matched-report.py "$LOGS" --large
```

Fe derives the 22 layers and identity ports for the compact Mixed22
shape. The builder checks the root (570250684) and all 92,274,688 port
exponents for range and identity classification. It materializes 352 MiB
of Montgomery factors. The current portable emitter limits each region to
128 MiB of parameters and 65,535 workgroups in X. At this depth that
allows widths seven and eight. The benchmark enumerates all three splits
independently of the definition. Fe CTFE now enumerates the covers.

The CPU reference uses iterative bit reversal and radix-two decimation in
time with ordinary modular multiplication. Every warmup and measured
spectrum is checked word for word on an impulse, deterministic pseudorandom
words and a repeating boundary vector. Inputs and outputs are in natural
order. Both implementations use the same pinned transfer protocol.
One sample is one 4M transform. No 4M Lean correspondence claim is made.

| RTX 5090, median of 96 samples | Device µs | Upload through readback µs |
| --- | ---: | ---: |
| sppark graph | 69.216 | 1650.602 |
| Fe 8 + 7 + 7 graph | 653.456 | 2260.137 |
| Fe 7 + 8 + 7 graph | 678.944 | 2309.274 |
| Fe 7 + 7 + 8 graph | 681.968 | 2289.407 |
| sppark stream | 79.984 | 1680.112 |
| Fe 8 + 7 + 7 stream | 662.160 | 2270.912 |
| Fe 7 + 8 + 7 stream | 687.536 | 2293.544 |
| Fe 7 + 7 + 8 stream | 689.680 | 2287.548 |

For this size the best generated graph took 9.44 times the device time
and 1.37 times the host time of the matched sppark graph. The expanded
parameters and strided placement are candidates for separate experiments.
These timings do not apportion the difference between them.

### Projecting repeated factors at 4M

For each layer, Fe computes the two local digits used by phase at compile
time. If either digit is always zero the row is constant. Otherwise their
union gives the slot bits to keep. The builder checks
`factor[i] == factor[i & keep]` at every slot before packing each row.
Sonatina 41619123 implements this projection for arbitrary parameter rows.
The client owns the equality check. The resulting table occupies 17,042,292
bytes, of which layer 16 accounts for 16 MiB. The two 11-layer regions
now fit the binding budget. Fe derives the split list from these row sizes.

Use the expanded OUT and freshly compiled NTT_LARGE executable above.
Use separate empty COMPACT and LOGS directories. Keep each plan, layout,
table and kernel set together because kernel filenames overlap.

```sh
mkdir -p "$COMPACT" "$LOGS"
cp "$OUT/sona_large.wasm" "$OUT/sona_butterfly.wasm.sona" "$COMPACT/"
node large/build.mjs "$COMPACT" "$EMIT_PASS" --compact
for i in 1 2 3 4; do
    gpu-run --exclusive --timeout 100 "$OUT/matched" "$OUT" "$COMPACT" > "$LOGS/matched-$i.log" || exit 1
done
python3 matched-report.py "$LOGS" --compact
```

| RTX 5090, median of 192 interleaved samples | Device µs | Upload through readback µs |
| --- | ---: | ---: |
| sppark graph | 75.376 | 1893.884 |
| Expanded 8 + 7 + 7 graph | 657.200 | 2550.893 |
| Projected 8 + 7 + 7 graph | 310.400 | 2152.650 |
| Projected 7 + 8 + 7 graph | 316.352 | 2141.930 |
| Projected 7 + 7 + 8 graph | 313.888 | 2149.979 |
| Projected 11 + 11 graph | 231.680 | 2066.468 |
| sppark stream | 85.744 | 1908.456 |
| Expanded 8 + 7 + 7 stream | 665.920 | 2516.329 |
| Projected 8 + 7 + 7 stream | 320.560 | 2149.164 |
| Projected 11 + 11 stream | 240.960 | 2076.231 |

Holding the 8 + 7 + 7 cuts fixed isolates the change in table layout and
addressing. Separating cache effects from instruction costs would require
additional measurements. The two-pass experiment changes region size,
workgroup size and global transfers together.

### Selecting a 4M cover in Fe

The 22 layers form an ordered set of cuts. Each legal interval between
cuts is a candidate pass. Fe computes parameter volume from the number of
retained bits per row, checks the binding and grid limits, and caps each
pass at the emitter's 16 KiB of shared storage. A forward recurrence
enumerates all legal covers for the experiment. Separately,
`parallel_plan::observed_segments` minimizes the number of full-array
traversals. A required boundary after layer eight forces 8 + 7 + 7.
A required boundary after layer one leaves no feasible schedule under
this grid limit. Both cases are compile-time assertions.

The builder independently walks the legal intervals using the actual
serialized lengths and checks exact set equality and minimal pass count.
It writes all controls to `plan` and the choice to `selected-plan`.
After the compact build above, run just the Fe selection against sppark.

```sh
gpu-run --exclusive --timeout 100 "$OUT/matched" --selected "$COMPACT"
```

The projected choice is 11 + 11. The expanded costs tie at three
traversals, so the planner's shorter-first tie break selects 7 + 7 + 8.
The timings above favor 8 + 7 + 7 among those controls. This objective
captures the number of global passes and cannot distinguish their
different placement costs.

### Sharing a layout between passes

Use Sonatina 15235fb8 or later and rebuild the Fe Wasm, compact artifacts
and NTT_LARGE driver above. The placement experiment assumes the selected
11 + 11 cover. Keep each layout's two kernels together. The outside order
remains natural, and the intermediate order is private.

```sh
node large/place.mjs "$COMPACT" "$EMIT_PASS"
for i in 1 2 3 4; do
    gpu-run --exclusive --timeout 100 "$OUT/matched" --placements "$COMPACT" \
        > "$LOGS/matched-$i.log" 2> "$LOGS/passes-$i.log" || exit 1
done
python3 matched-report.py "$LOGS" --placements
python3 large/pass-report.py "$LOGS/passes-1.log"
gpu-run --exclusive --timeout 100 "$OUT/matched" --selected "$COMPACT/chosen"
```

Write the logical slot as x + 2048 y. Adjacent producer lanes vary x.
Adjacent consumer lanes vary y. For B = 2^r the common physical slot is

    (y mod B) + B * (x + 2048 * floor(y/B)).

Dividing by B recovers x in the low 11 quotient bits. The remaining
quotient bits and the remainder recover y. The builder checks this inverse
for every slot of every timed layout. The backend applies a stable
partition of address bits at the two endpoints, preserving the logical
indices for the twiddle factors and local exchanges.

| r | Estimated store + load sectors | Graph µs | First pass µs | Second pass µs |
| ---: | ---: | ---: | ---: | ---: |
| 0 | 4 + 32 | 225.008 | 93.712 | 143.360 |
| 1 | 8 + 16 | 202.192 | 93.952 | 118.784 |
| 2 | 16 + 8 | 194.048 | 96.512 | 108.544 |
| 3 | 32 + 4 | 200.608 | 109.440 | 102.400 |
| 5 | 32 + 4 | 209.536 | 120.960 | 98.304 |
| 11 | 32 + 4 | 208.688 | 120.416 | 98.304 |

Graph times are RTX 5090 medians over 168 samples per variant. The matched
sppark graph took 66.752 µs. Upload through readback took 1978.129 µs
at r = 0 and 1978.183 µs at r = 2. The pass columns are from a separate
stream run with a timing event at the cut, 36 samples per variant.
They include instrumentation and should not be added to predict graph time.

Fe evaluates all twelve r values using distinct 32-byte sectors touched
by a 32-lane instruction on each side of the cut. The JS check explicitly
counts addresses. These estimates are not hardware counters. The model
was added after the sweep. Equal weights tie r = 1 and 2. Preferring fewer
load sectors breaks that tie. The model misses the differences among r >= 3.
The search currently fixes the cover before considering placement.

### Invocation-private cuts

For a pass of width 11 there are 1024 pairs and 256 invocations. A run
of k private exchanges requires 2^k pairs per invocation. Each output
inserts one local digit. If the top bit now belongs to a thread, the
next pair needs two owners and the exchange must be shared. Otherwise
the inserted digit stays local and selects one of the thread's results.
Sonatina 631d8e5c checks this condition before forwarding values and
alternates scratch banks by shared exchange count. Publishing an
intermediate copy leaves that choice intact.

Fe enumerates 1024 masks. The builder independently routes the actual
2048 slots per layer and finds 504 legal masks, four of them with seven
private exchanges. Run with fresh compact artifacts as above.

```sh
node large/place.mjs "$COMPACT" "$EMIT_PASS" --private
for i in 1 2 3 4; do
    gpu-run --exclusive --timeout 100 "$OUT/matched" --private "$COMPACT" \
        > "$LOGS/matched-$i.log" 2> "$LOGS/passes-$i.log" || exit 1
done
python3 matched-report.py "$LOGS" --private
python3 large/pass-report.py "$LOGS/passes-1.log" --private
```

| Group widths per pass | Barriers | Registers by pass | Graph µs |
| --- | ---: | --- | ---: |
| Eleven singles | 10 | 34, 43 | 194.448 |
| Five pairs then one | 5 | 46, 48 | 196.544 |
| 3 + 3 + 3 + 2 | 3 | 47, 48 | 198.096 |
| 3 + 3 + 2 + 3 | 3 | 47, 48 | 197.120 |
| 3 + 2 + 3 + 3 | 3 | 46, 48 | 197.984 |
| 2 + 3 + 3 + 3 | 3 | 48, 48 | 197.360 |

RTX 5090, median of 168 measured samples each, sppark 67.408 µs.
Both passes use the same cut mask here. The control is byte-identical
to the two-digit placement. It won all four runs. The most aggressive
masks cut shared loads and stores from 80 each to 24 each per thread
per pass in PTX, but changed ownership and register allocation too.
Keep the control as default. Minimizing barriers alone misranks these
candidates.
