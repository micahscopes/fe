# What the RTX 5090 measurements tell the Fe compiler

All runs here use the forward BabyBear NTT at 4,194,304 elements in
natural order, with Fe pass widths 7,2,7,2,4. The host is resident.rs
over wgpu Vulkan. Start with the emitted shaders from 0183bdaa62.
The times are GPU timestamps in microseconds, with one timestamp pair
per pass. Read a row as a comparison within its experiment. These are
separate runs, so adding savings across rows is unjustified. Every
reported native trial passed the full dense check before timing ten
all-ones iterations. No browser overhead is present.

## Which layer knows enough to act?

The Fe definition owns transform meaning. Its CTFE specialization can
recognize the terminal phase law and derive which twiddle factors are
one. A loaded parameter table requires a value check or a contract.
A buffer of the right size alone does not establish that contract.
The terminal simplification reduced the last pass from 39.2 to 32.1 µs.

The compiler owns integer semantics, target features and effect
preservation. The GIR simplifier can discharge a repeated underflow
check using a dominating comparison and stable operands. No field
knowledge is needed. Guard.lean proves the arithmetic implication.
It also lists sufficient bounds for carries. Using those bounds in
general requires evidence of canonical residues and a widening
product contract. The proof does not verify the Rust traversal.

The backend can implement an exact widening product differently by
target, conditional on capability. Subgroup operations need a uniform
collective and a checked width. Scope, ordering, ownership and visible
intermediate results constrain the admissible schedules. A schedule
chooses among those legal implementations using device costs. The
host bridge owns parameter bindings and reuse across submissions.

## Code generation and parameter traffic

Run resident SHADERS trace-native poll with no extra argument or
append fixed or int64. Run in baseline, fixed, int64, int64, fixed,
baseline order. Report with python3 trace_native.py SHADERS LOG.

| Probe | Compute | Between passes | Total |
| --- | ---: | ---: | ---: |
| Original | 300.688 | 62.384 | 362.880 |
| Fixed bindings | 300.048 | 46.400 | 346.784 |
| Native u64 product | 292.752 | 54.736 | 347.616 |
| Native u64 product | 293.008 | 54.336 | 347.184 |
| Fixed bindings | 299.792 | 46.272 | 345.488 |
| Original | 300.864 | 56.144 | 357.184 |

The fixed variant preallocates a whole root table per pass to move
parameter copies out of the timing window. This costs about 80 MiB
extra at 4M for the five-pass path. A separate small immutable
dispatch binding is the practical experiment to try next. The int64
control substitutes only the body of mul_wide in both shaders. This
uses a native capability beyond the portable browser path.

With the GIR guard optimization, the cooperative and private SPIR-V
each lost 79 words. Median compute times in ABBA order were 300.944,
300.576, 300.720 and 300.752. There is no material gain here.

## Layout and collective scope

Generate controls with python3 layout_probe.py SHADERS OUT VARIANT,
then resident OUT trace-native poll VARIANT. Use a different output
directory per variant. Variants wrap the emitted Fe function in
experimental WGSL. The two eight-tile controls need 512 invocations
per workgroup. The other two require 32-lane subgroups. The experiment
covers valid transforms. Fault equivalence on malformed inputs remains
a gate before adopting any of these wrappers.

| Variant | First tile pass | Second tile pass | Total |
| --- | ---: | ---: | ---: |
| linear8 | 83.360 | 87.888 | 343.920 |
| striped8 | 83.200 | 77.632 | 333.200 |
| paired | 101.552 | 109.296 | 382.560 |
| subgroup | 104.560 | 112.656 | 389.808 |
| subgroup | 104.720 | 112.608 | 388.800 |
| paired | 101.776 | 109.360 | 383.120 |
| striped8 | 83.248 | 77.616 | 333.328 |
| linear8 | 83.664 | 87.920 | 343.744 |

Striping assigns adjacent invocations to adjacent tiles. It changes
both global access and scratch access. The second pass benefits most,
consistent with the first pass already having contiguous stores.
Without transaction counters this does not isolate coalescing.
The paired control assigns two logical butterflies to each invocation.
Replacing its shared memory with a general four-way shuffle gather
slowed both passes. That result concerns this particular gather.
More specialized routes may need fewer shuffles.

## Driver evidence

Build pipeline_stats.rs with ash 0.38 and naga 29.0.4 with WGSL input
and SPIR-V output. Pass shader paths as arguments. This creates
standalone sibling pipelines using VK_KHR_pipeline_executable_properties.
The driver returned no internal representations. Its reported local
memory sizes exceeded 68 billion, so no spill counts are inferred.
Binary sizes and register counts are aggregate evidence only.

| Shader | Registers | Binary bytes | Shared bytes |
| --- | ---: | ---: | ---: |
| Private before terminal specialization | 64 | 68736 | 512 |
| Private after | 64 | 89344 | 0 |
| Original cooperative | 26 | 7680 | 528 |
| linear8 | 28 | 11392 | 4128 |
| striped8 | 28 | 11520 | 4128 |
| paired | 34 | 13952 | 512 |
| subgroup | 38 | 13696 | 0 |

The guard optimization left binary sizes and register counts unchanged
in both original pipelines. The standalone compilation can differ from
wgpu's internal compilation and equal sizes do not prove identical code.

## Terminal identity specialization

For an eligible terminal cut, the last layer's low mask is N/4
and its high mask is N/2. Both bits are in the register digit.
Twelve of sixteen positions have exponent zero, the remaining four
have exponent N/4. The terminal fast path checks the actual reduced
identity once, then emits four plain butterflies and four with one
weighted operand. A non-identity table entry uses the full expression.
The trace script counts mathematical factors before this rewrite.

In a separate ABBA trace, the terminal pass took 32.032, 27.584,
27.616 and 32.096 µs. The totals were 356.720, 351.472, 358.944
and 363.664 µs. The timings for layout and int64 above predate
this last specialization. No combined speedup is assumed.

## Whole transform with the two Fe specializations and GIR cleanup

Run resident SHADERS native poll in ABBA order with A at 53ec6302fc
and B including the final layer. These use only outer GPU timestamps.
The native controls above are disabled. Run the upstream sppark NN
fixture twice. Each median excludes warmup and pools 20 samples.

| Size | Fe A GPU µs | Fe B GPU µs | CUDA GPU µs | Fe A host ms | Fe B host ms | CUDA host ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 4M | 359.696 | 346.864 | 63.296 | 5.367 | 6.094 | 6.958 |
| 65K | 27.376 | 27.456 | 10.272 | 0.297 | 0.210 | 0.161 |

The 4M device reduction is 3.57%. The 65K path has no terminal
four-layer pass. Host latencies include harness-specific transfers
and synchronization. The 4M host result regressed in this sample.

## Backend-generated interleaving and Fe selection

The compiler's lower_striped_exchange takes a logical tile count and
an enabled thread budget. For T in {1,2,4,8}, physical invocation x
owns logical lane x/T in tile x%T. Group g covers logical groups
g*T through g*T+T-1. Each tile has its own atomic failure flag and
128-word scratch slice. Every invocation reaches both barriers even
if its own logical tile failed. Striped.lean checks the bijection and
scratch disjointness. The cooperative_faults integration test rotates
an assertion failure through all four tiles in a 256-thread workgroup
and checks every word of the result against the sentinel or identity.

Use the shapes_matrix cooperative_tile and compact_ntt exports.
Run resident SHADERS trace-native poll with no extra argument and
then tiles-2, tiles-4 and tiles-8, then in reverse order. Eight
requires 512 threads. These are direct compiler outputs. The earlier
layout_probe.py controls are unnecessary for this experiment.

| Tiles | Threads | Pass at 0 µs | Pass at 9 µs | Total µs | Reverse total µs |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 64 | 92.016 | 94.768 | 351.952 | 352.992 |
| 2 | 128 | 84.272 | 78.592 | 330.240 | 328.672 |
| 4 | 256 | 80.400 | 73.520 | 319.840 | 320.816 |
| 8 | 512 | 83.968 | 77.808 | 337.008 | 332.016 |

Fe CTFE takes the ascending pass sums in nanoseconds for path 72724
(encoded as 17879). It selects a common layout within a 256-thread
budget. Other paths fall back to a single tile. The reverse sweep
is excluded from pricing. For 4M, resident SHADERS native poll
tiles-auto requests command 0xfffffff5. The Fe setup shader writes
the selected tile count into word zero of the parameter buffer and
the path into word N+1. The host checks the count against the
enabled device limits before the first layer overwrites word zero.
The default command, smaller transforms and browser retain their
previous layout. No adoption of this NVIDIA profile on AMD is implied.

With outer timestamps alone, compare native poll in ABBA order,
A with no extra argument, B with tiles-auto. Both B runs reported
four tiles. The dense result passed all four times. Medians of 20
timed 4M runs per variant were 347.088 µs and 318.368 µs on device
(8.27% reduction), 5.640 ms and 6.946 ms host. A fresh two-run
sppark NN control measured 59.328 µs and 6.596 ms. The device gap
is 5.37×. The slower host sample warrants separate investigation.

## Browser layout selection on AMD RDNA 3

Use check.js on Chromium WebGPU with the six names formed from
cached, cached2, cached4 and suffixes @measured, @exposed, in that
order within each layout. Each name maps to b65536.wgsl. Pass the
three corresponding cooperative WGSL files by stem as the final
argument of check(shaders,65536,18,false,true,null,layouts). Each
round rotates the first program. Round zero is warmup. The three
inputs cycle through a dense ramp, an impulse and boundary words.
Check every coefficient and the promised first-layer snapshot.

Fe selects one shared cooperative pipeline for the two known paths.
The ascending run supplies summed median compute times rounded to
whole nanoseconds. Rerun for 30 rounds each in orders 4,2,1 and
2,1,4. The following medians pool these 60 held-out samples per row.
GPU span includes gaps. Host time includes transfer and readback.

| Schedule | Tiles | Compute µs | GPU span µs | Host ms |
| --- | ---: | ---: | ---: | ---: |
| 772 | 1 | 276.238 | 328.116 | 3.1 |
| 772 | 2 | 280.307 | 333.847 | 3.1 |
| 772 | 4 | 272.111 | 322.726 | 3.1 |
| 1177 with snapshot | 1 | 287.559 | 366.308 | 3.0 |
| 1177 with snapshot | 2 | 281.327 | 360.917 | 3.1 |
| 1177 with snapshot | 4 | 271.911 | 351.360 | 3.1 |

The browser bridge uses the Fe-selected tile count for both profiles.
Each seven-layer pass dispatches 128 workgroups of 256 invocations.
The explorer reports the physical workgroup, lane and tile within
the workgroup. The separate RTX replay retains one tile. The Lean
launch certificates verify the physical extents and optimality under
the recorded interval prices. The layout selection is a subsequent
measurement on the chosen paths, with no claim of joint optimality.

## Joint choice of browser layout and pass boundaries

The earlier two-step choice is superseded by a nested Fe CTFE search.
For each of three layouts Fe solves two independent shortest-path
problems, one with a required publication after layer one. It chooses
the layout minimizing the sum for one run of each profile. Each
nonfinal edge pays a 22,905 ns gap. The terminal layer, observer and
capability constraints apply before pricing. This model assumes a
shared pipeline and equal profile weights.

| Tiles | Private path | Snapshot path | Combined modeled ns |
| --- | --- | --- | ---: |
| 1 | 277 | 1717 | 669807 |
| 2 | 277 | 1177 | 660109 |
| 4 | 277 | 1717 | 635501 |

The independent enumeration includes 5,593 ordinary and 3,152 snapshot
covers per layout, including the width-four candidates pruned by Fe.
BrowserPlans.lean checks both actual launch traces and the lower bounds
for competing paths at all three layouts under the recorded prices.
The theorem concerns modeled work. Real GPU performance requires a run.

For the paired comparison, use check.js with four entries mapped to
b65536.wgsl in this order, then in reverse order. Use cached4@measured,
cached4@s772, cached4@exposed and cached4@s1177@exposed. Pass 65536,
36, false, true, null and {cached4}. The explicit paths are the previous
schedules. The exposed suffix requests a full first-layer snapshot check.
Round zero is excluded and the order rotates each round. The following
are medians across 72 held-out runs per schedule on AMD RDNA 3 WebGPU.

| Widths | Compute µs | GPU span µs | Host ms |
| --- | ---: | ---: | ---: |
| 772 | 272.692 | 327.415 | 3.4 |
| 277 | 252.134 | 293.231 | 3.5 |
| 1177 | 271.771 | 352.562 | 3.5 |
| 1717 | 269.546 | 350.538 | 3.4 |

The ordinary schedule gains 10.4% in GPU span. Placing the pair first
uses the specialized four-point implementation. The snapshot gain is
only 0.6%. There is no consistent improvement in host latency.

## Five dispatches with the arithmetic removed

Compile traffic.rs with the same wgpu and pollster as resident.rs.
Run on Vulkan with support for 1024 invocations per workgroup.
Each sample reads and writes 4,194,304 words five times, 160 MiB of
logical traffic. The diagnostic preserves the pass widths and global
address sets. It omits field operations, local exchange, twiddles and
fault reporting. It checks every final word against the inverse
permutation after filling the destination with a sentinel. Each case
runs twice in mirrored order with one warmup and ten timed iterations.

| Diagnostic | Median GPU span µs |
| --- | ---: |
| Contiguous copy | 75.46 |
| Permutation with one tile | 220.88 |
| Four tiles | 109.89 |
| Eight tiles | 84.26 |
| Sixteen tiles | 88.06 |
| Four tiles with immutable parameters | 100.48 |
| Same, one compute pass | 74.11 |
| Contiguous, immutable, one compute pass | 34.14 |

One compute pass still contains five dependent dispatches. It also
removes intermediate timestamp pairs in this diagnostic. These times
describe executable controls. They cannot establish DRAM bandwidth
or a lower bound for all schedules. Eight tiles win over four here
but lose in the full transform. Price complete compositions in CTFE.

Repeat with full Fe shaders via resident SHADERS native poll PROBE.
Use tiles-4, fixed-4, joined-4 and then reverse that order. All three
use two outer timestamps only. All six dense checks passed. Medians
exclude round zero and include 20 measurements each.

| Probe | GPU µs | Host ms |
| --- | ---: | ---: |
| tiles-4 | 321.024 | 7.187 |
| fixed-4 | 306.576 | 7.078 |
| joined-4 | 286.336 | 4.652 |

The fixed and joined controls duplicate the entire parameter table
per dispatch outside timing. A practical implementation should split
the small per-dispatch header from shared roots. Group dispatches only
when their dependencies and observable effects permit it. Host times
varied substantially. Compare GPU spans for this experiment.

## Shared table and separate header

Run resident SHADERS native poll with tiles-4, shared-4, joined-4
and then in reverse order. The same RTX 5090 checked all six dense
vectors. Each row includes 20 timed repetitions excluding warmups.

| Probe | GPU µs | Host ms |
| --- | ---: | ---: |
| tiles-4 | 316.448 | 5.398 |
| shared-4 | 286.896 | 6.894 |
| joined-4 | 286.368 | 5.516 |

The shared path keeps the setup table at binding 2 throughout. Each
dispatch binds eight bytes at binding 3 for its starting layer and
radix. The exchange wrapper reads the layer and checks its range.
Fe lane code retains only its read access to binding 2. The shared22
private stage consumes both header words. All five dispatches still
have separate status buffers and a single outer timestamp pair.

The new path removes five extra 16 MiB tables for 40 bytes of logical
headers. Buffer allocation granularity and driver metadata are extra.
The 0.53 µs difference from joined-4 is small. The slower host median
does not support claiming an end-to-end improvement. Use shared-auto
to read both the cover and the tile count from Fe setup on the 4M path.
The native runner is an experiment. The browser ABI is unchanged.

In a separate shared-auto run, Fe selected four tiles and widths
7,2,7,2,4. Both the width-two reference and the selected schedule
passed the dense check. The selected GPU median was 285.856 µs over
ten timed trials after warmup.

## Which boundary is worth changing?

An internal edge at depth d can have its own permutation P. The
producer stores logical value x at P(x) and the consumer loads the
same address. Keep the natural layout at both external endpoints.
The algebra in verification/EdgeLayout.lean proves cancellation for
arbitrary pure passes, injectivity and the 22-bit range for each
placement. Run lean -DwarningAsError=true on that file. It uses
bv_decide with its native proof checker. The printed axiom lists
include the native checker. This does not verify shader lowering,
fault behavior or the correspondence of the emitted code to the model.

Run python3 edge_probe.py SHADERS DEST followed by zero or more of
the edge names below. Use distinct directories. The script is a
diagnostic on compiler output, independent of the Fe code generator.
The fixture uses widths 7,2,7,2,4. Each swap exchanges equally sized
fields of a 32-bit word address, counting bits from zero. The read
and write variants bring one or three lane bits into adjacent memory
positions around the second cooperative pass.

| Edge | Depth | First bits | Count | Dynamic µs | Specialized µs |
| --- | ---: | --- | ---: | ---: | ---: |
| Natural | | | | 287.216 | 267.600 |
| first | 7 | 0 and 7 | 2 | 294.576 | 272.784 |
| read | 9 | 2 and 15 | 1 | 292.864 | 268.384 |
| write | 16 | 2 and 9 | 1 | 292.848 | 268.992 |
| read3 | 9 | 2 and 15 | 3 | 294.656 | 271.408 |
| write3 | 16 | 2 and 9 | 3 | 296.880 | 271.600 |
| read write | 9 and 16 | as above | 1 | 297.184 | 269.584 |
| read3 write3 | 9 and 16 | as above | 3 | 302.256 | 276.192 |

For each column run resident DEST native poll with shared-auto or
edge-auto respectively, in row order and then reverse. The specialized
diagnostic checks each actual dispatch header against its expected
position before using a literal position. It also specializes the
private radix. Each cell reports the median of 20 timed transforms
after excluding warmups. Each run passed the dense check. The two
columns are separate sweeps. None of these swaps improved the median.
The strongest signal was the natural-order control with constant
pass arguments. Small differences can be noise.

## Specialize from the selected Fe cover

Generate the shaders with the full shapes_matrix test and FE_GPU_OUT_DIR.
Run resident SHADERS native poll PROBE for shared-auto, generated-auto
and placed-auto, then repeat in reverse order. Save stdout and stderr
in placed-I-PROBE.log and placed-I-PROBE.err respectively, starting
with I equal to one. Follow with sppark.cu linked against upstream
08033103c14ff3c742e710b9463dde42acc0f058 twice with I equal to seven
and eight and PROBE equal to cuda. Run python3 placed_report.py LOG_DIR.

| Implementation | GPU µs | Host ms |
| --- | ---: | ---: |
| shared-auto | 286.800 | 6.869 |
| generated-auto | 278.512 | 7.312 |
| placed-auto | 267.168 | 7.037 |
| sppark CUDA | 60.368 | 6.652 |

All Fe rows use compiler output directly. The private_stages generator
walks RTX22 at compile time. It quotes the position and radix into a
checked entry for each private pass. The generated-auto variant uses
these entries and keeps the cooperative positions dynamic. The
placed-auto variant also fixes each cooperative digit position in
the backend wrapper. The exporter interprets lane zero of the Fe setup
kernel and derives both private and cooperative starts from its plan. The selected artifact checks its position before
writing any result. The private kernel also checks its radix. Tests
include valid positions supplied to the wrong specialization.

The combined GPU improvement is 6.85% relative to shared-auto, leaving
a 4.43× device ratio to CUDA. This is native Vulkan on the RTX 5090.
Compilation and table setup precede timing. Host measurements include
transfer and synchronization and show no improvement in this sweep.

## Changing the schedule in a warm compiler

The compact_ntt test first generates the current cover, then changes
the in-memory price lookup to withdraw prices for schedules longer
than four passes, then restores the original source. No file on disk
changes. On all three generations the test compares the interpreter's
setup plan with the presence or absence of each possible private
entry point. On the first two generations it exports the selected
shaders and checks that incorrect private headers fault before writing.
The four-pass run uses the one-tile fallback because the layout prices
are specific to the original cover.

Use fresh FE_GPU_OUT_DIR output. Run resident DIR native poll placed-auto
and resident DIR native-reverse poll placed-auto, first with DIR set
to that output, then to its repriced subdirectory. Each directory has
the artifacts required for this comparison. The selected schedule
and the width-two control run in both orders. GPU medians below exclude
warmup and pool twenty samples for each selected schedule on RTX 5090.

| Widths | Tiles | Private starts | Cooperative starts | GPU µs | Host ms |
| --- | ---: | --- | --- | ---: | ---: |
| 7,2,7,2,4 | 4 | 7,16,18 | 0,9 | 267.136 | 6.171 |
| 7,7,4,4 | 1 | 14,18 | 0,7 | 343.568 | 6.916 |

Every dense vector passed. The hardware runs initially withdrew only
the two cheapest prices. The broader filter in the final regression
test generated byte-identical shaders for both directories. This
comparison changes both schedule and tile count. It cannot attribute
the difference to either choice independently.

## Joint selection of the cover and a tile count for each exchange

The previous comparison confounded two choices. Its one-tile fallback
applies to commit 8836e7814a. Current placed-auto asks setup for
command 0xfffffff4. Word zero now carries three bits per cooperative
pass, low digit first. Private passes consume no digit. The old
0xfffffff5 command still returns one common count. Both commands
publish the same cover in the last word.

The first search nominates two covers from the older 46 observations,
the unrestricted winner and the best with at most four passes.
Specialized timings then price all nine pairs of tile counts in each.
An exchange reads and writes natural global addresses regardless of
its workgroup size. This makes every pair legal within the device
limit. Fe checks exact coverage, tile digits, thread limits, and
absence of extra digits before comparing complete schedules. The
observations apply to this 4M field, shape and GPU only.

| Widths | Tiles in order | Calibration µs | Reverse µs |
| --- | --- | ---: | ---: |
| 7,2,7,2,4 | 1,1 | 307.072 | 307.616 |
| 7,2,7,2,4 | 4,4 | 266.848 | 266.384 |
| 7,7,4,4 | 1,1 | 344.784 | 343.776 |
| 7,7,4,4 | 4,4 | 291.088 | 290.672 |
| 7,7,4,4 | 1,4 | 283.584 | 283.424 |

Each cell is the median of ten GPU spans after warmup. Both passes
use the same 128-word logical tile. A count of one, two or four
means 64, 128 or 256 physical threads. The four-pass result improves
by 17.6% on the held-out run relative to its previous one-tile
fallback. With four tiles fixed on both passes, the five-pass cover
still wins by 24.288 µs. Comparing these covers also changes the work
done inside each pass.

After recompilation, all 19 timed shader files in the two directories
matched their calibration versions byte for byte. Setup changed.
Fresh placed-auto runs in both orders selected 4,4 and 1,4 respectively.
The GPU medians were 266.288 and 282.816 µs, host medians 6.704 and
6.614 ms, each over twenty timed transforms. Both schedules and the
width-two reference passed dense checks. These are native RTX 5090
measurements. The browser schedule is unchanged.

### Reproduction

Use the compact_ntt test export described above. Call the original
directory current and its repriced subdirectory alternate when naming
logs. Run resident DIR MODE poll price-tiles for both directories with
MODE native, then in reverse directory order with MODE native-reverse.
Save stdout and stderr as cross-CASE-MODE.log and .err. Use
python3 cross_report.py LOGS --train for the PLACEMENTS literal.
Only forward prices enter CTFE. Rebuild the test export and repeat
with placed-auto and the joint- prefix. To check the shipped prices
against the recorded device traces, run the following from this folder.

```sh
python3 cross_report.py "$LOGS" --certificate verification/Placement.lean
lean -DwarningAsError=true verification/Placement.lean
```

For a new calibration, the ranking may differ. The report checks
trace order, device identity, dense checks, both actual setup choices
and the price table. Lean checks that the chosen indices minimize
the finite lists of recorded times separately in each direction.
The Python trace extraction is trusted. This is neither a proof of
universal performance nor a proof of the shader arithmetic.

## Browser comparison on the Radeon 780M

Chromium reported AMD RDNA 3. Each trial transforms one 65,536-word
BabyBear vector forward in natural order. The timer runs from the
first input copy through a JavaScript-readable result view. No extra
copy to retain that view is charged on either side. Setup, compilation,
reference computation and verification are outside the timed region.
Fe includes command encoding, transfers, GPU execution, timestamp and
fault readback, and mapping. Plonky3 includes conversion to and from
the field representation and allocation inside the Rust wrapper.
Every output word was checked against a BigInt reference.

| Implementation | Median ms |
| --- | ---: |
| Fe WebGPU, 2,7,7 | 3.50 |
| Plonky3 Radix2Bowers | 4.35 |
| Plonky3 Radix2Dit | 5.70 |
| Plonky3 Radix2DFTSmallBatch | 5.80 |
| Plonky3 Radix2DitParallel | 7.70 |

The four Plonky3 0.8.0 algorithms ran single-threaded with Wasm SIMD
enabled, including the parallel algorithm. No thread pool was used.
Fe's median GPU span was 291.667 µs, including inter-pass gaps.
That figure excludes host transfers. Across the four blocks the
Bowers medians ranged from 3.70 to 5.30 ms and Fe from 2.90 to
3.75 ms. Interpret the pooled 1.24× ratio as a device-specific result.

Build plonky3/Cargo.toml with cargo build --locked --profile test-release
--target wasm32-unknown-unknown and RUSTFLAGS="-C target-feature=+simd128".
Load check.js and plonky3/measure.js. Call compareBrowser twice with
base64 shape_control.wasm, b65536.wgsl and cached4.wgsl as strings,
with reverse false then true. Each block after warmup rotates 24 trials
over dense, impulse and boundary inputs. Pool 96 trials per method.

## Browser layout comparison

Call compareTiles with b65536.wgsl, an object containing cached,
cached2 and cached4 shader strings, and measured or exposed. Run each
order with reverse false then true. Both profiles selected four tiles
for both exchanges in the independent sweep, with 27 timed runs per
candidate in each order. Median GPU spans for that pair were
292.1 and 292.2 µs for the ordinary profile and 347.2 and 346.1 µs
for the profile that also reads back layer one. The ordinary cover
was 2,7,7. The snapshot cover was 1,7,1,7.

Fe checks at compile time that sharing a single pipeline attains the
minimum modeled cost for both reader contracts even when each pass
can choose independently. BrowserPlans.lean checks a common lower
bound across all three edge sets for each contract. This depends on
the price model and budget. At 128 threads the native sensitivity
test finds a strictly cheaper mixed layout. The preview still ships
one shared pipeline for the measured 256-thread budget.

### Cyclic square on browser WebGPU

For a forward transform F of size N, F² is N times index negation.
Thus for y = F(x), the coefficients of x² modulo X^N − 1 are
F(k ↦ y[−k]²/N). This lets the two transforms share the selected
cover and roots. Fe emits the seven launches (2,7,7 / point / 2,7,7).
The pointwise kernel folds reversal and scaling into one pass.
The browser harness varies only how the first spectrum crosses the
submission boundary. This is a diagnostic outside the preview.

Run check.js compareSquare(b65536, cached4, square16, encoded, reverse, 24)
with the three WGSL texts and base64 compact Wasm, once per Boolean
reverse setting. Chromium on AMD RDNA 3, BabyBear, N = 65536.
Medians of 48 timed samples per row after one warmup per run,
rotating order and three inputs.

| First spectrum | Pass sum µs | GPU span µs | Host ms |
|---|---:|---:|---:|
| Single submission | 518 | 636 | 3.4 |
| Wait for status and guards | 522 | 626 | 6.3 |
| Also download and copy spectrum | 520 | 626 | 6.6 |
| Also reupload spectrum | 520 | 625 | 6.9 |

Span sums first-to-last pass intervals per submission, excluding the
host wait between submissions. Host time starts before input and guard
uploads and ends at final mapping, before CPU validation. Every run
checks statuses, output guards and every coefficient against a BigInt
reference that reverses after the second transform. Six positions per
input also use direct cyclic convolution. Downloads check the full first
spectrum. The largest observed host penalty came from waiting even
without downloading that spectrum. These timings include browser
synchronization and depend on the device and runtime.

The launch certificate script checks both covers against the recorded
forward calls and rejects stale plan words. Lean checks the underlying
forward plans. Run `lean -DwarningAsError=true Square.lean` in this
directory for the conditional composition proof, reversal bounds and
concrete normalization factor. The product theorem proves the cyclic
convolution law for all pairs of vectors over Fin 2013265921 with
65536 positions and root 1421947380. The inversion proof pairs a frequency
sum with a translate that negates it for each nonzero frequency.
The composed theorem proves the complete direct-sum identity for
arbitrary inputs, including both Montgomery scale factors. Separate
lemmas check the generator exponent and frequency reversal. The
proof uses the mathematical contract of Montgomery multiplication.
Correspondence with the word-level reduction, generated schedule
and GPU execution remains separate work.

### Isolating workgroup barriers and scratch layout

Use `python3 barrier_probe.py DIR OUT MODE` with separate directories
for fenced, double, stripe and xor. These are diagnostic rewrites of
the two placed-4 shaders in the selected five-pass export. Run
`resident DIR native poll placed-auto` on the RTX 5090 for each row
in a series, then reverse the order. Every run verified all 4194304
dense results before timing. GPU medians exclude warmup and pool 20
samples per row.

| Series | Scratch layout | Barriers per cooperative pass | µs |
|---|---|---:|---:|
| A | Original | 14 | 266.560 |
| A | Alternating pages, separate phase fault slots (fenced) | 14 | 277.808 |
| A | Same, omit second barrier (double) | 7 | 276.784 |
| B | Original | 14 | 266.336 |
| B | Tile in low bits (stripe) | 14 | 266.512 |
| B | Same with slot XOR (xor) | 14 | 272.288 |

The next phase's first barrier protects the previous reads before
the same page is reused. The last phase has no later reuse. The
extra storage and changed fault bookkeeping together cost more than
the observed saving from removing the barriers. Neither remapping
improved the complete transform. This leaves the cost of avoiding
shared exchanges altogether open. No fault-equivalence claim on
invalid inputs is made and none of the variants ship.

### Selecting a widening multiply by enclosing pass

This standalone diagnostic takes the same trusted 4M artifacts as
placed-auto. It emits SPIR-V 1.3 through Naga 29.0.4, then optionally
substitutes OpUMulExtended for the two-u32 mul_wide body. The result
is reordered from low/high to Fe's high/low pair. Both arms remove
OpName records and omit ArrayStride on the workgroup scratch types.
SPIRV-Tools rejected the explicit stride on Workgroup arrays under
Vulkan 1.1 validation. The check runs on every final binary before the
driver receives it. The probe assumes the exact reviewed mul_wide
body, storage ABI and full-sized buffers. A name match alone could
never justify this rewrite in the compiler.

Build resident.rs as above with --cfg spv_probe, adding --extern naga
with wgsl-in and spv-out, and linking the SPIRV-Tools C API. The run
used the sources in spirv-tools-sys 0.13.2. To build a local shared
validator with Bash from that package's root use

```sh
mkdir -p obj
for src in spirv-tools/source/{,val/,util/}*.cpp; do
  [[ $src == */mimalloc.cpp ]] && continue
  g++ -std=c++17 -fPIC -DSPIRV_LINUX -Igenerated -Ispirv-tools \
    -Ispirv-tools/include -Ispirv-headers/include \
    -Ispirv-headers/include/spirv/unified1 -c "$src" -o "obj/$(basename "$src").o"
done
g++ -shared obj/*.o -Wl,--no-undefined -o "$OUT/libspv.so"
```

Add `-L native="$OUT" -l dylib=spv -C link-arg=-Wl,-rpath,"$OUT"`
to rustc. Use a separate executable for the probe. It requires
wgpu's PASSTHROUGH_SHADERS feature and explicit pipeline layouts.
The usual resident build has no such dependency.

```sh
i=0
for p in limbs cooperative private extended extended private cooperative limbs; do
  i=$((i+1))
  gpu-run -- "$OUT/bench" "$DIR" native poll placed-auto "$p" \
    >"$LOGS/splitspv-$i-$p.log" 2>"$LOGS/splitspv-$i-$p.err" || exit 1
done
python3 spv_report.py "$LOGS"
```

Each policy has two runs in mirrored order, with a dense correctness
check and ten timed all-ones trials after warmup in each. Medians on
the RTX 5090, same 7,2,7,2,4 schedule and four tiles per exchange.

| Passes using OpUMulExtended | GPU µs | Host ms |
|---|---:|---:|
| None | 267.456 | 12.432 |
| Both cooperative passes | 257.296 | 12.525 |
| Three private passes | 302.064 | 12.831 |
| All five | 291.456 | 12.499 |

The narrower policy saved 3.8% on device with no host improvement.
The two effects have opposite signs. A single device-wide arithmetic
price would miss this. These data do not identify a register spill,
prove the machine instructions selected by the driver, or measure
a direct Fe SPIR-V backend. No browser artifact changed.

### Fe selects the inner product policy

The first four calibration runs supply PRODUCT_PRICES. Reverse runs
are excluded. The Fe constant product_plan filters by outer cover,
tile placement and available implementations, then expands the
chosen class policy into one bit per pass. A missing calibration
selects limbs. Command 0xfffffff3 opts into the native probe, with
bit 31 marking the response, bits 16–30 carrying product choices
and the low half carrying the original tile counts.

Repeat the previous loop with limbs fe fe limbs, prefix feprod-
and run `python3 spv_report.py "$LOGS" --fe`. A fresh export gave
267.488 µs for limbs and 256.928 µs for Fe's mask 5. Host times
were 12.409 and 12.499 ms. All six timed shader inputs matched the
calibration files byte for byte. The repriced 7,7,4,4 export with
one and four tiles returned mask zero and passed the dense check.
The binary substitution remains a Rust diagnostic. The browser
certificates cover the browser plans only.

### Shared arithmetic and exchange entry

The pure Fe operation weighted_pair<M: MulWide32> accepts two
Montgomery residues and their two factors. computed_region derives
the factors from the root. cached_region obtains them through its
read-only table effect. The same weighted_pair produces the pair
of values and both source ports for either case. provider_law checks
all seven phases and 64 lanes across three providers. The region
test compares native widening and limb products across every legal
start of the seven-layer pass in the 16-layer transform.

With this code the repeated four-run --fe comparison measured
268.064 µs for limbs and 257.280 µs for Fe selection, with host
medians 12.360 and 12.451 ms. The native SPIR-V diagnostic still
uses a binary substitution. NativeMul32 in Fe exercises the CPU
path, while the portable GPU path uses LimbMul32.

For table-based exchanges, fe_gpu::lower::lower_table_with accepts
a consumer of CheckedExchange. The same verified access rights and
geometry precede WGSL emission or inspection. The consumer chooses
its return type. A future binary backend must implement the storage,
barrier, fault and output semantics independently. This interface
does not provide a direct SPIR-V emitter.

### Cooperative dispatch contract

The compiler and resident host share DigitDispatch for fixed-position
exchanges. Regenerate the placed exports before running this host.
The first line carries the depth, tiles, position, threads, groups
and shared bytes. The host compares the requested layout and device
limits before compiling that exchange. The shader still checks the
runtime header. The record is a compatibility check for trusted
artifacts, with no guarantee against edits to the shader body.

On the RTX 5090 the Fe-selected 4M pass pair used 8192 groups of
256 threads with 2064 shared bytes each. Both dense checks passed.
As a negative control copy the exported directory, replace
placed-4-0.wgsl with placed-4-9.wgsl, and repeat placed-auto fe.
The width-two reference still runs. The selected program must stop
with a stale exchange descriptor before launching its first exchange.

### Changing ownership inside a cooperative pass

Use the same 4M Fe setup and five entries as placed-auto fe. Build the
SPIR-V diagnostic above with an additional --cfg route_probe for both
controls. ROUTE must be separate from the input directory. Run from compact.

```sh
node route_probe.mjs "$WASM" "$DIR" "$ROUTE"
for path in "$DIR" "$ROUTE" "$ROUTE" "$DIR"; do
    gpu-run -- "$OUT/route" "$path" native poll placed-auto fe || exit 1
done
python3 ntt_ops.py "$DIR"
```

The Fe Wasm export exchange_partner carries the masks derived from
transporting the logical route. The Node diagnostic checks logical
pairing by forward insertion at every layer before emitting the two
specialized wrappers. These wrappers depend on the specific Fe lane
function and table. They cannot specialize arbitrary dynamic gathers.
Their distinct header requests 32768 groups of 32, one tile per full
subgroup. Neither wrapper is enabled in portable emission.

RTX 5090, native wgpu Vulkan with the Fe-selected product mask 5.
All four runs verified the dense geometric input before timing. The
table pools twenty measured transforms per row, excluding warmup.

| Ownership | GPU µs | Host including transfer and readback, ms |
|---|---:|---:|
| Interleaved four-tile shared control | 257.024 | 9.861 |
| One tile, changing ownership and XOR exchange | 343.200 | 7.038 |

Host measurements varied markedly between control blocks. The new
candidate loses on the device. It also changes workgroup size and
global access. At input the 32 lanes read 32 words spaced 32768
words apart. The old mapping interleaves groups of four adjacent
words. No transaction counts or causal attribution follow. Test a
joint change of load layout and exchange before promoting a schedule.
The valid-input experiment does not establish simultaneous fault
equivalence. Keep the existing path as the default.

The source-level count in ntt_ops.py distinguishes field products
from machine instructions. For 22 layers both paths compute 46137344
butterflies. Fe uses 41943041 nonidentity data products with a cached
table. The upstream narrow CUDA model counts 48234496 data products,
7340032 root updates and 2223608 partial root products. These counts
exclude setup, representation conversions, reduction internals and
address arithmetic. They cannot predict issue counts or elapsed time.

### Grouping, staging and round specialization

Fe CTFE derives the input basis for four or eight subgroups. The
diagnostic checks every address, then optionally stages four words per
invocation through shared memory. The 32-lane stripe touches eight or
four aligned 32-byte sectors for one input load, respectively. Direct
subgroup loads touch 32. This is a count of distinct addresses at that
granularity. No memory transaction counters were collected.

Use the route_probe and spv_probe build above. Set DIR to an unmodified
shader export, WASM to the compact module, BENCH to the diagnostic,
CUDA to the upstream sppark executable and LOGS to an empty directory.
Use the same RTX 5090 throughout. From compact, in Bash, run

```bash
set -e
run_series() {
    local series=$1 i=0 mode
    shift
    for mode in "$@"; do
        i=$((i+1))
        if [[ $mode == cuda ]]; then
            gpu-run -- "$CUDA"
        else
            gpu-run -- "$BENCH" "$LOGS/$mode" native poll placed-auto fe
        fi >"$LOGS/$series-$i-$mode.log" 2>"$LOGS/$series-$i-$mode.err"
    done
}
mkdir -p "$LOGS/rankgpu"
cp "$DIR"/*.wgsl "$LOGS/rankgpu/"
for mode in direct4 stripe4 direct8 stripe8; do
    node route_probe.mjs "$WASM" "$DIR" "$LOGS/$mode" "$mode"
    node route_probe.mjs "$WASM" "$DIR" "$LOGS/unroll$mode" "$mode" unroll
done
node route_probe.mjs "$WASM" "$DIR" "$LOGS/unrollshared" shared unroll
run_series stripe rankgpu direct4 stripe4 direct8 stripe8 stripe8 direct8 stripe4 direct4 rankgpu
run_series rounds rankgpu unrolldirect4 unrollstripe4 unrolldirect8 unrollstripe8 unrollstripe8 unrolldirect8 unrollstripe4 unrolldirect4 rankgpu
run_series sharedrounds rankgpu unrollshared unrolldirect4 unrolldirect4 unrollshared rankgpu
run_series routehold cuda unrolldirect8 rankgpu rankgpu unrolldirect8 cuda
python3 route_report.py "$LOGS"
```

Each cell is the pooled GPU median in microseconds for 20 measured 4M
transforms. Blocks reverse order. Independent jobs sometimes interleaved
on the shared device. All Fe blocks passed the dense geometric check.
The upstream control and Fe both checked a perturbed warmup and every
coefficient of each timed all-ones input.

| Layout | Loop | Seven explicit rounds |
|---|---:|---:|
| Four subgroups, direct | 280.352 | 230.192 |
| Four subgroups, staged | 285.632 | 234.240 |
| Eight subgroups, direct | 277.120 | 219.072 |
| Eight subgroups, staged | 283.456 | 223.728 |
| Original shared exchange, separate matched series | 257.168 | 220.464 |

Staging cost more in each matched pair. The original shared path
keeps both barriers per round. Specializing only its phase index
captured most of the improvement. A shader listing alone cannot
identify which driver optimizations caused that change.

| Fresh comparison | GPU µs | Host ms including transfers |
|---|---:|---:|
| Original shared path | 257.312 | 12.314 |
| Eight subgroups, direct, unrolled | 219.520 | 12.866 |
| Upstream sppark NN | 59.552 | 7.298 |

Keep device and host conclusions separate. The subgroup diagnostic
is 3.69 times the CUDA device time. It did not improve the host median.
The subgroup adapter remains an experiment with a different geometry
from the original Fe-selected four tiles. Its masks and striped address
maps come from Fe. The diagnostic chooses the geometry and unrolling.
The native product experiment still uses SPIR-V substitution.

The checked WGSL emitter also accepts RoundForm::Unrolled for the
original shared exchange. Its default is Loop. Both use the same
authorized lane and the same placement, barriers, status and guards.
The shapes_matrix test exports unrolled-COUNT-START.wgsl alongside
placed-COUNT-START.wgsl. The wrapper expansion needs no subgroup
features and can be compared byte for byte to the shared control.

### Selecting the exchange loop in Fe

The native diagnostic can ask Fe to choose the round form by using
`fe-rounds` instead of `fe` with the same spv_probe build. Use a fresh
shapes_matrix export. The route_probe option is unnecessary here.
The experiment targets the measured RTX 5090 configuration only.

```sh
for policy in fe fe-rounds fe-rounds fe; do
    gpu-run -- "$BENCH" "$DIR" native poll placed-auto "$policy" || exit 1
done
```

The CTFE input ROUND_NS uses only the first sharedrounds blocks
(256784 ns loop, 220480 ns expanded). The held-out reverse blocks
measured 257536 and 220464 ns. The prices are for the entire cover,
four tiles at both exchanges and native product mask 5. The planner
falls back to the loop for a different composition or an expansion
budget below seven copies. The budget limits generated code. It is
independent of hardware subgroup support.

Setup command 0xfffffff2 returns the original cover, tile counts and
product mask. In word zero bits 31 and 30 identify this format and
bit 29 selects expansion. The exporter interprets this setup to name
the selected artifact at each measured position. The resident host
executes the same setup and loads the matching geometry and form.
Keep the manifest and shaders from the same trusted export. The
descriptor checks geometry and cannot authenticate a renamed body.
The older 0xfffffff3 product-only request remains available.

The compiler test changes just prices, then just expansion budget, in
one database. Each reselects the loop without changing placement or
product choices. Withdrawing the long-cover prices changes both pass
positions and tile counts, also selecting loops. Restoring the source
recovers the original recipe. The browser setup uses a separate size
guard and has no 4M selection dependency.

The final matched run above measured 257.424 µs for fe and 220.912 µs
for fe-rounds on the GPU. Both host medians rounded to 12.392 ms.
Twenty samples per policy excluded warmup and the dense check.
Both selected WGSL exchange files matched the earlier shared unroll
diagnostic byte for byte. The experimental native SPIR-V product
substitution remains common to the two runs.

## Exchange bounds on browser WebGPU

Run `node time-preview.mjs before.html after.html` and repeat with
`reverse` as the last argument. Evaluate each emitted function in a
secure Chromium WebGPU page with timestamp-query. Use preview.mjs
bundles with identical Wasm and private shaders. Only cached and tile
are replaced. Both variants run the same launch.js with per-profile
timestamp resources, concurrent Fe waves and per-pass readback.
Discard the first pair in each order. For each profile and vector sum
the timestamp deltas over its transform passes, excluding setup.
These sums include any contention during a pass and omit host gaps.

AMD RDNA 3, 65,536 elements, median µs over 24 transforms per cell
(eight launches with three vectors each), compiler aeda925124 versus
its parent with identical Wasm:

| profile | prior | bounds |
|---|---:|---:|
| cached measured | 261.711 | 250.771 |
| cached exposed | 287.040 | 273.212 |
| RTX schedule replayed on AMD | 282.230 | 270.447 |
| private measured (unchanged) | 389.050 | 391.515 |
| private exposed (unchanged) | 411.472 | 416.381 |

Cached measured improved in both orders (262.212 to 251.272 and
257.163 to 245.642). Control movement reversed direction. Whole
instrumented runProfiles wall medians were 531.0 and 528.7 ms for
device setup, pipeline creation, all five profiles, checks and release.
No material startup gain established. This uses the temporary preview
adapter and does not measure the production bridge.

### Last scratch use

Unrolled exchanges retain each store-to-read barrier and all reuse
barriers except the terminal one. ExchangeOrder.lean checks the
2n−1 bound under explicit all-lane epoch ordering assumptions. It
does not prove a GPU memory model. The matrix checks failure on each
tile in the first, middle and final rounds. On the RTX 5090 the two
14-barrier process medians were 209.696 and 209.760 µs, versus 209.680
and 209.568 µs for 13 barriers, ABBA, ten measured transforms per
process. All five shader files of the experimental variant matched
the subsequent compiler output byte for byte. No meaningful speedup.

### Register exchange after range analysis

On the RTX 5090, repeat the route series above using the post-760ffcbc37
matrix export. Keep the compact Wasm and private passes identical. Use
the spv_probe + route_probe runner with multi-subgroup support. Prepare
the baseline by placing the compiler's selected-expanded shaders under
the names expected by the fe policy. In Bash, reuse run_series above.

```bash
mkdir -p "$LOGS/shared"
cp "$DIR"/*.wgsl "$LOGS/shared/"
for i in 0 9; do
    cp "$DIR/selected-expanded-4-$i.wgsl" "$LOGS/shared/placed-4-$i.wgsl"
done
for mode in direct8 direct4 stripe8; do
    node route_probe.mjs "$WASM" "$DIR" "$LOGS/$mode" "$mode" unroll
done
run_series fresh shared direct8 direct4 stripe8 stripe8 direct4 direct8 shared
python3 route_report.py "$LOGS" fresh
```

| Cooperative geometry | GPU µs first | GPU µs reverse | pooled GPU µs | pooled host ms |
|---|---:|---:|---:|---:|
| Shared, four tiles | 209.888 | 209.904 | 209.888 | 12.5854 |
| Direct, eight subgroups | 207.600 | 207.712 | 207.616 | 13.1005 |
| Direct, four subgroups | 217.808 | 217.776 | 217.808 | 13.6227 |
| Staged, eight subgroups | 212.384 | 212.640 | 212.576 | 12.2964 |

All blocks passed full dense validation. Each reports ten measured
4M transforms with Fe-selected product mask 5. The direct eight-subgroup
diagnostic saves 1.1% device time. Its geometry and shuffle implementation
change together. The comparison cannot isolate barrier latency. No
host improvement established. Keep the portable shared path as default.

### Exact remainder strength reduction

Guard.lean proves two conditional subtractions suffice for all unsigned
32-bit inputs at the BabyBear modulus. No range contract on buffers is
assumed. The diagnostic changes only from_residue in the two cooperative
kernels. With the preceding shared and direct8 directories prepared:

```bash
cp -r "$LOGS/shared" "$LOGS/rx-shared"
cp -r "$LOGS/direct8" "$LOGS/rx-direct8"
python3 remainder_probe.py "$LOGS"
for name in base subtract baseFast subtractFast; do
    mv "$LOGS/rem-$name" "$LOGS/$name"
done
run_series rem base subtract baseFast subtractFast subtractFast baseFast subtract base
python3 route_report.py "$LOGS" rem
```

On the RTX 5090 the shared device median fell from 209.856 to 209.120 µs,
and direct8 from 207.616 to 206.992 µs. Host medians in the same order
were 13.153, 13.002, 13.134 and 13.005 ms. All eight blocks passed dense
validation. The under-0.4% device change does not justify a compiler
policy on this evidence. This comparison measures replacing remainder
with equivalent arithmetic. Eliminating normalization entirely would
require separate evidence of canonical input at every use.

### Matched Vulkan pipeline statistics for the 4M schedule

The earlier statistics helper used a three-buffer group zero. Discard
its results for four-buffer shaders. The corrected helper binds four
storage buffers plus status and shares SPIR-V emission, scratch layout,
product selection and Vulkan validation with the timing runner. Link
pipeline_stats.rs with libspv as above. Use the shared and route
directories prepared for the register exchange series.

```bash
gpu-run -- "$OUT/stats" --extended \
  "$LOGS"/{shared,direct8,direct4,stripe8}/placed-4-{0,9}.wgsl \
  --limbs "$LOGS"/shared/pass{07,16,18}.wgsl
gpu-run -- "$OUT/stats" --extended "$LOGS"/shared/pass{07,16,18}.wgsl
```

RTX 5090 driver statistics for mask 5, in starting-layer order within
each row. Binary size is bytes. These are standalone Vulkan pipelines.

| Pass | Registers | Binary size | Shared bytes |
|---|---:|---:|---:|
| Shared 0, 9 | 22, 22 | 21760, 22016 | 2064 |
| Direct4 and direct8 0, 9 | 22, 24 | 35584, 36480 | 0 |
| Staged8 0, 9 | 23, 24 | 40064, 41088 | 4096 |
| Private 7, 16 | 40, 40 | 16128, 16128 | 0 |
| Private 18 | 56 | 43392 | 512 |

Changing only the private products to extended gave 39, 39, 48
registers and 14336, 14336, 45184 bytes. No speedup follows from
register counts alone. The highest count occurs outside the cooperative
exchange. Check terminal-pass cost separately before changing the plan.
The rebuilt route runner verified all 4194304 outputs for both control
and selected schedules. The selected median was 209.696 µs over ten
warm measurements. SPIR-V word counts agreed with the statistics path
in dispatch order (6782, 17750, 6786, 17746, 17746).

### Terminal product and dispatch structure

Build resident.rs with spv_probe and route_probe as above. Use the
shared directory from the matched pipeline experiment. The fe-terminal
diagnostic asserts the exact cover and mask 5, then sets bit 4 only.

```bash
for mode in trace-native native; do
    i=0
    for policy in fe fe-terminal fe-terminal fe; do
        i=$((i+1))
        stem="$LOGS/terminal-$mode-$i"
        gpu-run -- "$OUT/terminal" "$LOGS/shared" "$mode" poll placed-auto "$policy" \
            >"$stem.log" 2>"$stem.err" || exit 1
    done
done
python3 terminal_report.py "$LOGS"
```

RTX 5090, medians over 20 measured transforms per cell. All eight
processes verified the dense control and the selected 4194304 outputs.
Separate compute passes carry individual timestamp pairs. The normal
joined compute pass uses one outer pair and the same fixed bindings.

| Dispatch and product mask | GPU µs | Host ms | Individual GPU µs in execution order |
|---|---:|---:|---|
| Separate 5 | 248.576 | 12.7444 | 48.352, 37.472, 43.424, 36.960, 27.456 |
| Separate 21 | 248.496 | 13.1202 | 48.336, 37.472, 43.456, 36.928, 27.520 |
| Joined 5 | 209.632 | 12.6580 | unobserved |
| Joined 21 | 244.672 | 12.7148 | unobserved |

Despite the terminal register reduction from 56 to 48, the joined
path regressed by 35.040 µs (16.7%). The split trace misses that
interaction entirely. Splitting changes both pass boundaries and
instrumentation. These data cannot distinguish driver scheduling,
synchronization or resource transitions. Preserve mask 5. A cost model
adding independent pass times would miss the interaction. Check adjacent
pipeline transitions under the actual grouping before generalizing
these prices to new schedules.

### Compute-pass boundaries under two outer timestamps

Use the same runner and directory as above. Bit i ends the current
compute pass after dispatch i. The control keeps its original grouping.
Every variant retains the same five dispatches, bindings and one queue
submission. Only the first and last compute passes write timestamps.

```bash
for cuts in 0 8 15; do
    i=0
    for policy in fe fe-terminal fe-terminal fe; do
        i=$((i+1))
        stem="$LOGS/cuts-$cuts-$i"
        gpu-run -- "$OUT/terminal" "$LOGS/shared" native poll placed-auto "$policy" "$cuts" \
            >"$stem.log" 2>"$stem.err" || exit 1
    done
done
python3 terminal_report.py "$LOGS" 0 8 15
```

RTX 5090, 20 measured transforms per cell, all 12 processes passed
dense verification. FNV-1a fingerprints over validated SPIR-V agree
across groupings and differ between policies only for the final module.

| Dispatches per compute pass | Mask 5 GPU µs | Mask 21 GPU µs | Mask 5 host ms | Mask 21 host ms |
|---|---:|---:|---:|---:|
| 5 | 209.584 | 244.640 | 12.6207 | 13.3370 |
| 4 + 1 | 214.432 | 214.576 | 12.7239 | 12.9145 |
| 1 + 1 + 1 + 1 + 1 | 237.776 | 238.048 | 12.8855 | 12.9039 |

One boundary before the final dispatch removes 34.912 µs of the
35.056 µs difference without adding timestamp queries. The boundary
costs 4.848 µs for mask 5 and saves 30.064 µs for mask 21. A constant
boundary charge independent of adjacent implementations cannot model
both signs. Keep the joined mask 5. This experiment identifies an
interaction at the compute-pass level. It does not distinguish Vulkan
command generation from driver decisions or localize the effect to
the immediately preceding dispatch.

### Fe selection of compute-pass groups

GROUP_NS contains the first block median per cell above, in ns.
The reverse blocks were held out. For masks 5 and 21 respectively,
held-out medians for cuts 0, 8, 15 were (209488, 214416, 238288)
and (244208, 214640, 238320). Both preserve the calibration winners.

Re-export compact_ntt from shapes_matrix and use the same native
SPIR-V runner with native poll placed-auto followed by fe-group or
fe-group-wide. No trailing boundary argument is allowed. Setup words
0xfffffff1 and 0xfffffff0 request free choice and a required final
wide product respectively. The high nibble A identifies the expanded
profile, bits 24..27 are cuts, bits 16..20 products and bits 0..15
placement. Zero declines an unsupported request. The benchmark
requires a successful selection. Existing setup commands are unchanged.

On the RTX 5090 the regenerated Fe setup selected products 5 with no
cut (209.552 µs) and products 21 with cut 8 (214.560 µs). Each ran ten
warm measurements and verified all 4194304 outputs. These prices apply
only to this measured device profile, cover and placement.

## Retaining the tile count for every launch

The 65,536-point planner retains both the minimum price and the winning
tile count for each possible seven-layer interval. Each layout exposes
the same canonical output addresses. Distinct starting layers remain
separate. The suffix search decides which intervals to use. The launch
expander reads the stored tile count at each selected start. The graph
recovers lanes and workgroups from that launch's extent. The single
pipeline preview checks at compile time that it can serve every selected
exchange. The diagnostic runner can switch pipelines within one transform.

Build the compact Wasm and put it beside b65536, cached, cached2 and
cached4 WGSL. Run the following from this directory. CAL holds the six
calibration captures from calibrateLayouts. Evaluate and call each
emitted async function on a WebGPU page supporting timestamp queries.

```sh
node check-layouts.mjs DIR json > plans.json
python3 layout_report.py CAL plans.json
node check-layouts.mjs DIR forward > forward.js
node check-layouts.mjs DIR reverse > reverse.js
node check-layouts.mjs DIR forward order > order.js
node check-layouts.mjs DIR reverse order > order-reverse.js
```

The mask bits admit one, two and four tiles respectively. Masks 1, 2
and 4 hold the layout fixed, 3 permits up to 128 invocations, and 7
permits up to 256. These limits constrain the planner on the same AMD
RDNA 3 device. All ten Fe plans agreed with independent enumeration of
cuts and layouts including four-layer passes. Each run checks all outputs
against a BigInt transform and checks the layer-one snapshot when requested.
A warm-up precedes 30 timed trials per candidate. The probe submits the
transform as a batch. The interactive explorer waits after each pass.

On four runs alternating forward and reverse program order, mask 3 used
one tile then two for both contracts. With a private intermediate it
beat both fixed alternatives within the 128-invocation limit in each
run. Median spans were 294–299 microseconds for mask 3 and 299–301 for
mask 2. With a snapshot, mask 3 lost to mask 2 in three runs. Their
cuts also differed. The measured interval model predicted the opposite.

The order controls keep the first publication and both tile counts fixed.
They shift the second private layer across the two exchanges, recomputing
the start of every interval. The mathematical layers remain in order.
With four tiles, 1+1+7+7 took 352.3 and 351.5 microseconds versus 360.5
and 362.4 for 1+7+1+7. The earlier private layer also won for each other
tested tile pair in both orders. Submission through readback remained
about 2.8–2.9 ms. This identifies an inaccurate ranking under the old
prices. The experiment cannot distinguish a change in device conditions
from an interaction between adjacent passes. Preserve the original
calibration and remeasure before changing the deployed choice.

With shaders regenerated after 63d7160d4a, the same Wasm plans and two
reversed replay orders, the private mixed pair took 285.8 and 287.6
microseconds versus 287.4 and 287.1 for two fixed tiles. With a snapshot
the mixed plan took 368.3 and 367.6 versus 352.0 and 351.5. The unrestricted
four-tile plan took 277.3 and 277.6 private, 351.9 and 350.7 exposed.

In separate order controls with those shaders, four tiles favoured
1+7+1+7 in both orders (334.8 and 333.8 microseconds versus 336.4 and
335.7 for 1+1+7+7). Two tiles still favoured the early private layer.
The old ordering result does not generalize. Keep whole-plan samples tied
to shader hashes and compare alternatives within the same run. The
separate runs had different absolute timings even for identical plans.

### Whole-program comparison with a first-layer observer

Use the same directory and browser procedure as above, adding frontier
after each mode (json, forward, reverse). Pass the three saved JSON files
in that order to layout_report.py after the calibration directory.
The first replay selects by median GPU span. The second evaluates the
choice with the variant order reversed. Each uses 30 timed rounds per
plan. The host supplies measurements and the offline comparison. Fe CTFE
enumerates the launches, including physical group counts, before timing.

The observer fixes the first pass at width one. For the remaining three
passes Fe tests all 216 combinations of private widths 1, 2, 4 and
cooperative width 7 at one, two or four tiles. Exactly 36 cover all 16
layers. Nine include two width-four passes. A dominance argument that
replaces a width-four pass with two passes changes the launch budget,
so it cannot prune this search. The independent recursive checker
compares the complete set including modeled prices.

For one RDNA 3 pair with the newer shaders the held-out median GPU
spans in microseconds were as follows.

| Thread cap | Interval choice | Whole-plan choice | Best on second run |
|---|---:|---:|---:|
| 64 | 374.3 | 360.2 | 360.2 |
| 128 | 366.2 | 352.9 | 352.9 |
| 256 | 351.9 | 341.4 | 341.4 |

All three trained choices moved the private layer earlier, retaining
the same two tile counts. This pair alone cannot establish a stable
preference given the earlier order controls. The cap filters eligible
workgroups on one device. The timings include snapshot copies and gaps.
The live planner still uses interval prices.

### Compile-time whole-program selection

The first forward frontier run supplies snapshot-profile.json. For each
of 36 plans keep 30 GPU spans after warm-up. The measured interval runs
and reversed run contribute no prices. Each six-bit field in the key is
eight times the width plus the tile count (zero for a private pass),
earliest pass first in the low bits. For this fixed-size, resident,
four-pass snapshot contract the key determines all starts and extents.

Fe checks those keys against its generated alternatives. It uses
parallel_plan::calibrated to rank complete observations under each thread
cap, with earlier candidates winning ties. The same function chooses
among the four cyclic-product implementations. The exported snapshot
choice identifies an existing launch sequence. The host checks its
median (rounded half up), membership and minimality before replay.
The shader hashes bind this profile to the four measured sources.
A Wasm rebuild is allowed if all physical choices and prices still agree.
The browser checks vendor and architecture. This does not identify a
specific board, browser version, driver or power state.

Run these commands from the compact ingot after building the Wasm and
placing the four matching WGSL files in DIR.

```sh
node check-layouts.mjs DIR verify calibrated
node check-layouts.mjs DIR json calibrated > plans.json
node check-layouts.mjs DIR forward calibrated > forward.js
node check-layouts.mjs DIR reverse calibrated > reverse.js
```

Evaluate each generated function on WebGPU and save its return value.
Run `python3 layout_report.py CALIBRATION plans.json forward.json reverse.json`
with the original tilecal files. The independent recursion checks both
the interval predictions and the complete physical alternatives against
the samples. The model and trained cost fields use different estimators.
Compare actual spans within a run.

| Thread cap | Model GPU span µs | Fe calibrated GPU span µs |
|---|---:|---:|
| 64 | 371.7 / 374.5 | 358.8 / 357.8 |
| 128 | 364.2 / 363.9 | 350.6 / 350.4 |
| 256 | 349.9 / 351.3 | 341.2 / 341.8 |

Pairs are fresh forward and reverse medians on AMD RDNA 3. Wall medians
were 3.0–3.2 ms. The replay batches passes into a resident submission.
The interactive explorer waits between passes and keeps its own model.

### Explorer with acknowledged submissions

For the historical scalar input ABI, use the harness at f08e40f791
or point FE_PROFILE_CLIENT at launch.js from that revision.
Use Fe 9c57e5e090 as the interval control and 260b4a7fef on
local/web-gpu-snapshot-ack for the experimental reader. The second
build repacks the selected physical passes in the browser encoding
and checks the shared pipeline. The b65536 shaders differ only in the
setup reply (221 versus 245). Every pass still needs its own checked
reply. An intentionally crossed pair refused to start the transform.

Each directory contains shapes_const_compact.wasm and b65536.wgsl.
Use -O 0 Wasm for both schedule builds. OPT is a build of the control
at -O 2. SHARED supplies cached4, win65536 and cachedWin WGSL.
Run the following in the compact ingot.

```sh
node check-acknowledged.mjs BASE ALT SHARED > order.js
node check-acknowledged.mjs BASE ALT SHARED crossed > crossed.js
node check-acknowledged.mjs BASE ALT SHARED repeat > repeat.js
node check-acknowledged.mjs BASE OPT SHARED wasm > opt.js
```

Evaluate each function on a secure WebGPU origin and save its result.
Use `python3 ack_report.py order.json repeat.json opt.json` for medians.
The probe instruments launch.js, preserves both overlapping Fe-selected
jobs and includes three inputs per profile. Total time includes device
and pipeline creation for all five transforms. It excludes the separate
product demo and page rendering. The snapshot timer covers one profile
from arena allocation through verification. Map times include scheduling
and other work while suspended. They cannot identify GPU execution time.

On Slab AMD RDNA 3 the order comparison took 155.6 versus 156.2 ms
for the snapshot, with the alternative faster in 4/12 pairs. Identical
builds also fluctuated (155.3 versus 179.5 ms over eight pairs).
Keep the interval choice for this transport. In a separate 12-pair run
changing only Wasm optimization, verification of six publications went
from 67.0 to 6.4 ms and all five profiles from 447.1 to 218.6 ms.

For the complete explorer use timeBundles(before,after) in check-preview.js.
Both arguments are downloaded HTML strings. The bundled comparison used
the existing explorer shaders, including the product. Median time from
iframe creation to observing a verified graph and visible product went
from 576.1 to 315.4 ms. The candidate won all 12 pairs after warm-up.
The Wasm includes newer planner code as well as -O 2. This measurement
excludes network time and uses five-millisecond polling.

### Bulk verification inputs

Compare the optimized scalar bundle at f08e40f791 with the bulk bundle
using timeBundles(before,after) on Slab Chromium. Each profile receives
three arrays of 65,536 u32 words. The 15 transfers now use 15 borrowed
vector callbacks instead of 983,040 scalar callbacks. A synchronous copy
preserves ownership across the generated writeBuffer batch.

In 12 fresh pairs after warm-up, median time to the first verified graph
was 400 ms scalar and 338 ms bulk. Bulk won all 12 pairs. A separate
timeBundles(before,after,12,true) run instrumented preparation through
the end of each upload batch's assembly. Its median sum over the 15
vectors was 71.35 ms scalar and 14.30 ms bulk. This includes generation
and the host copy. It excludes queue writes, GPU work and network time.
Use paired comparisons within each run because baseline timings varied.
