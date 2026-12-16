# One Orbit computation, several targets

The portable definition lives in perturb_reference. A single-word
input is sufficient to specialize one camera to a checked map. The
home constants are the camera's Q96 expansion, zoom bits and budget.
The dynamic entry takes the same camera as eleven shared words at binding 3.
The full home entry is a migration test. A successful norm alone does
not qualify a backend to replace the renderer.

| Boundary | Shared invariant | Decision left to the consumer |
| --- | --- | --- |
| Fe definition | One escape decision, one ordered chain of faults. The distance estimate affects only colour. | Direct evaluation or a certified prefix followed by the same recurrence. |
| Fe schedule | Rank feasible choices with parallel_plan. Expose the cost of the chosen implementation to its parent. | Compile-time limb prices and setup cost. Actual certified prefix lengths depend on the view. |
| Portable IR | Value types, effects, calls, control flow and checked failures survive specialization. | Today the input is the Wasm-flavoured Sonatina dump. Replace recognition of Wasm panic calls with a typed failure before ABI lowering. |
| Compute program | The same inputs, outputs, fault channel, launch shape and ownership obligations apply to each target. | Checked maps allow lane-local exits. Cooperative exchanges require total helpers and uniform barriers. |
| Target writer | Reflect the bindings each entry actually uses. | WGSL sanitizes names. SPIR-V binds descriptor sets. Only a proven exchange may omit initialization of shared memory. |
| Host | A failed lane preserves the sentinel. A partial final group touches neither output nor status beyond the input. | The generated WebGPU bridge and a native Vulkan host implement different submission and readback operations. |

Keep the browser and device APIs out of the mathematical definition.
A CUDA lowering needs its own checked status and ownership tests. Wasm
and EVM can evaluate the same arithmetic without emulating GPU barriers.

## Reproduce from the Fe root

Use a synthesis compiler and the Sonatina shader-backend example
emit_checked_map. OUT is an absolute build directory.

```sh
probe=demos/orbit/perturb/sonatina
fe build "$probe" --backend wasm -O 2 --emit ir,wasm --out-dir "$OUT"
for entry in orbit_norm orbit_order orbit_product; do
    "$EMIT" "$OUT/sona_orbit.wasm.sona" "$OUT/$entry.wgsl" "$entry"
    "$EMIT" "$OUT/sona_orbit.wasm.sona" "$OUT/$entry.spv" "$entry"
    node "$probe/check.mjs" "$OUT" "$entry" > "$OUT/$entry.js"
done
"$EMIT" "$OUT/sona_orbit.wasm.sona" "$OUT/orbit_home.wgsl" orbit_home
```

Invoke each generated async function in a WebGPU context. Each case
first tests Wasm values and exact 36-byte revert payloads. The device
check uses the NTT record harness and checks the corresponding output
and status words independently, including guard words. SPIR-V generation
by itself gives no evidence of Vulkan execution.

For the whole camera replay, CONTROL contains the Fe camera and reference
Wasm exports, their manifests, and the compatibility explorer_preview.wgsl.

```sh
node "$probe/check-home.mjs" "$OUT" "$CONTROL" > "$OUT/home.js"
```

The generator checks 32 interval witnesses with 1,024 fractional bits.
The resulting async function checks all 16,384 packed Wasm outputs against
the compatibility renderer. It is a prerequisite for interpreting a
difference in the new GPU backend. It does not execute a Sonatina shader.

### Native replay

Each control writes a little-endian cases file with one input, expected
fault and expected output per row. The NTT and checked-map replays use
the same SPIRV-Tools validator. Build
`demos/shapes-const-probe/compact/sonatina/checked-vulkan.rs` with Rust
2024, wgpu 29, pollster 0.4 and the SPIRV-Tools C library. Run only on
the trusted compiler artifacts produced above. The replay binds the input
at its exact size and extends both output bindings by one sentinel word.

```sh
checked-vulkan "$OUT" orbit_norm orbit_order orbit_product
```

On the RTX 5090 and Slab RDNA3 the three controls each matched all
4,097 rows, including 1,761 norm assertions, three ordered arithmetic
failures and 2,046 product overflows. The product oracle uses BigInt.
These results establish agreement on the tested cases. No speed
comparison between devices follows from them.

### Dynamic camera and sparse repair

Each lane reads one absolute pixel index. The read-only shared parameters
are side, iteration limit, binary32 half-span, and two signed Q96 camera
coordinates of four words each. The CPU oracle passes these same words
as arguments. The shared buffer is independent of the number of pixels.

```sh
for entry in orbit_home orbit_distance orbit_view orbit_view_distance orbit_repair; do
    case "$entry" in
        orbit_home|orbit_distance) words=0 ;;
        *) words=11 ;;
    esac
    for target in wgsl spv; do
        "$EMIT" "$OUT/sona_orbit.wasm.sona" "$OUT/$entry.$target" "$entry" "$words"
    done
done
node "$probe/check-home.mjs" "$OUT" "$CONTROL" --sonatina --shared > "$OUT/view.js"
node "$probe/check-home.mjs" "$OUT" "$CONTROL" --sonatina --shared --distance > "$OUT/view-distance.js"
node "$probe/check-repair.mjs" "$OUT" > "$OUT/repair.js"
checked-vulkan "$OUT" orbit_view:11 orbit_view_distance:11 orbit_repair:11
```

For the fixed camera omit --shared. For a comparison against the deployed
compatibility shaders omit --sonatina. Every portable replay appends an
invalid lane to test fault status, preservation of failed outputs and
partial workgroup bounds. The repair probe uses all five unresolved pixels
of the 1,000× camera below. A second argument selects a JSON capture of
req and indices. The capture may still have unresolved words, which must
stay pending on all targets.

### Full-resolution speed test

Run the async expression in rate.js on the deployed page with no argument
to compare a deliberately imprecise f32 control. It uses device timestamp
queries, a warmup, and five timed dispatches. The page counter includes
the visible crop, intermediate previews, readbacks, colour work and all
repairs. It excludes pipeline warmup. The f32 timing excludes colour,
presentation and the final readback. Pass 'host' to feed zero samples
through the viewer without running a GPU calculation. Use 'live' for
an ordinary page run. The probe requires an unchanged viewer template.

The fixed viewport is 2,544 × 1,343 CSS pixels at device scale one.
The current viewer caps the backing square at 2,048 and samples a
2,048 × 1,082 crop. This is below native display resolution. A fully
refined realtime result requires a fresh complete frame, with no host
repair, provisional colours, or unresolved samples. Measure sustained
presentation cadence as well as computation time. The probe alone
cannot demonstrate that result.

### Colour transfer control

```sh
node "$probe/bake-palette.mjs" "$CONTROL"
node "$probe/check-palette.mjs" "$CONTROL" > "$OUT/palette.js"
```

The offline bake enumerates every escape phase through Fe Wasm. It stores
the interior colour, 4,097 run offsets and pairs of phase and RGBA words.
Each page begins with an explicit colour. The build refuses pages with
more than five runs, then compares all escape and distance lookups to
the original Fe exports. The diagnostic shader measures the lookup over
a synthetic mix of 2,215,936 interior, escape and distance samples. It
excludes transfer and display. An unresolved word must be handled before
this stage. The lookup is valid for final RGBA only. Retain OKLab for any
operation whose semantics require blending before display transfer.

### Device-local precision choice

The fused entry evaluates the same definition at preview precision and
repeats uncertain lanes at repair precision. An unresolved word remains
a publication failure. No renderer is allowed to promote it to interior.

```sh
"$EMIT" "$OUT/sona_orbit.wasm.sona" "$OUT/orbit_refined.wgsl" orbit_refined 11
"$EMIT" "$OUT/sona_orbit.wasm.sona" "$OUT/orbit_refined.spv" orbit_refined 11
node "$probe/check-refined.mjs" "$OUT" > "$OUT/refined.js"
```

Evaluate the generated async expression on Orbit with timestamp queries.
The separate reference render captures the compatibility shader's sample
words before CPU repair. The five pending locations must match the fixed
fixture. Their expected values are computed by Fe Wasm and checked against
independent intervals in check-repair.mjs. The candidate sees only pixel
indices and a single shared camera buffer. Every output and every status
word is read back for verification. Device timestamps include the compute
passes. The host timing includes queue waits and final readback, excludes
initial uploads and excludes compilation. Neither measures presentation.

### Sparse production pass

To add the wider Sonatina shader to the compatibility viewer, copy
orbit_repair.wgsl into its asset directory and add --repair to deep.mjs.
The standard input shader, camera and Fe Wasm worker can be retained.
The worker is the final fallback for PENDING. The first repair compiles
the pipeline. Each batch passes up to 4,096 absolute pixel indices,
and checks the status plane and both guard words before painting.
Compilation failure retains the old Wasm path. A runtime fault stops
publication. A superseded frame cannot publish an old result.

The sparse kernel computes a Q169 orbit rounded on the same Q96 camera
grid. The last outward radius scale allows a larger margin near escape.
Escape counts are certified. The fractional phase is a colour estimate.
As with the previous Wasm repair, the fallback shade uses the smooth
escape phase even when distance shading was requested.

Set ALL_POINTS=1 to check every resolved sample in a large captured
fixture against the Q1024 oracle. Run check-interior.mjs with the probe
directory to exercise both interior tests on the independent CPU path.
The new interior tests apply only to the portable grid entry and have
no effect on the compatibility shader.

### Device-resident tile experiment

A tile proposes a common lower bound on the first escape. Only a prefix
covering the entire requested budget can replace a pixel computation.
A partial prefix has no outgoing state. Every pixel there starts from
zero and retains the usual precision escalation. This tests escape mode.

In Q27 units the tile encloses the orbit at centre + reach h, |h| ≤ 1,
by z + b h with residual at most e. Start all three at zero. Update
z by the centre's ordinary recurrence and b by 2 z b + reach with the
old z. The residual is bounded by 2 |z| e + (|b| + e)² plus rounding.
Charge 2 units for the truncated positive bounds, 8 for the four doubled
products of the linear coefficient and 4 for the constant term. Accept
a step only when the resulting disk is strictly within radius two.
A full prefix says nothing about membership beyond this finite budget.

The producer stores the origin and a continuation flag. Its output and
status are private to this request. Bind both to the following dispatch
with the same immutable camera and tile size. Expansion width must equal
the square of that size. Lane j denotes row j / edge, column j % edge.
Producer failure propagates to every child before any parent value load.
Never import a flag from a host request or reuse it across camera changes.

After building the probe above, run the following from the Fe root.

```sh
node "$probe/check-prefix.mjs" "$OUT"
for target in wgsl spv; do
    "$EMIT" "$OUT/sona_orbit.wasm.sona" "$OUT/orbit_tile.$target" orbit_tile 12
    "$EMIT" "$OUT/sona_orbit.wasm.sona" "$OUT/orbit_region.$target" orbit_region 13
    for edge in 4 8 16 32; do
        "$EMIT" "$OUT/sona_orbit.wasm.sona" "$OUT/child-$edge.$target" orbit_child 12 --expand "$((edge*edge))"
    done
done
node "$probe/check-tiles.mjs" "$OUT" > "$OUT/tiles.js"
for edge in 4 8 16 32; do
    node "$probe/check-regions.mjs" "$OUT" "$edge" > "$OUT/regions$edge.js"
done
```

Invoke the generated async functions on the Orbit origin with timestamp
queries available. The first checks prefixes against visible escape
counts. Each regions probe warms once and compares disabled and enabled
in AB, BA, AB order. Rows give the enable flag, producer milliseconds,
summed GPU milliseconds, elapsed through queue completion and elapsed
through validation mapping. The last tile row includes padding outside
the visible crop. Every valid output must match the reference on the crop.
One invalid origin tests status propagation and untouched values.

To enable the tile schedule in the viewer, place orbit_region.wgsl and
child-4.wgsl alongside the existing viewer assets. Add --tiles to the
deep.mjs export and serve the two hash-suffixed WGSL files beside the
page. The page requests them only for large escape views. The camera
phases partition the visible tile grid. Run check-tiles.mjs in the
parent directory with orbit_camera.wasm to check clipped edges and
disjoint coverage. The comparison harness forces its reference iframe
onto the original grid path even when the viewer supports tiles.
