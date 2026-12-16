# Compact transform on pair compositions

A transform of a product first transforms its outer coordinate, then applies a phase, then transforms the inner coordinate. Read the Pair leaves from left to right. Every gap between consecutive leaves has exactly one responsible composition, their lowest common ancestor. The phase for that composition acts at that gap. The first layer has no preceding gap and uses the identity factor.

At a cut let g be the product of the completed sizes and f the product of the remaining ones. Store the state in position j·g+u, with 0 ≤ j < f and 0 ≤ u < g. If the two children at the gap have sizes a and b, the exterior sizes are h=g/a and r=f/b. The local coordinates are floor(u/h) and floor(j/r), and the local root is ω^(h·r). Thus the phase exponent is

    floor(u/h) · floor(j/r) · h · r

This is the same phase as in the compositional transform. A butterfly combines slots i and i+N/2. Its two outputs acquire a new frequency bit, so the destinations are floor(i/g)·2g + i mod g and that address plus g. The last layer leaves f=1 and natural frequency order.

Fe computes the layer descriptions from the actual shape at compile time. One descriptor per binary layer represents the whole graph. The complete array for Bush<4> has 16 descriptors and represents 524,288 butterflies. Execution still needs data buffers. This version computes phases on demand. It is a structural derivation for binary shapes, while full const interpretation of the generic map and scan closures remains open.

## Checks

- Run `fe test --backend native -O 0` on this ingot. The 16-point check tracks intermediate slot renamings and compares every ordered edge and weight against the original labelled computation. Both input and output must be in natural order. Larger checks compare with direct sums.
- Run `lean Layer.lean` for the address recovery and local phase identities. They concern the mathematical model.
- The GPU test `compact_ntt` in `crates/gpu/tests/shapes_matrix.rs` emits validated shaders into FE_GPU_OUT_DIR. It exercises three associations at 256 on the interpreter and software Vulkan. The 65,536-point shader is intended for hardware testing.
- The DevTools fixture `check.js` accepts a dictionary of those shader sources, a size and a repeat count. It computes independent expectations, records producer status and the output guard at every pass, and compares every final word. It is measurement infrastructure outside the application. The first round is warmup.

## Reusing and fusing layers

In the test fixture the suffix `@1`, `@2` or `@4` requests a power table and groups that many consecutive binary layers in a pass. No suffix uses a single parameter word and computes the powers on demand. The same Fe entry produces the optional power table when given the reserved command 0xffffffff. Word zero of the table is reserved for the next layer index. When present, the final extra word specifies the local transform size, 2, 4 or 16. The test verifies every power before using it, then checks every pass status before publishing the output. Resident mode submits all passes together and snapshots each guard and fault before reusing buffers. Intermediate results stay private.

For local size R, a worker gathers R slots separated by n/R. If g frequencies were complete before this pass, the local slot t·w+q after log₂(w) further layers represents the global slot

    floor((i+t·n/R)/g) · g · w + q·g + i mod g

The next butterfly combines slots separated by R/2 locally and n/2 globally. The two destinations add the new bit to q. See `Layer.fusedStep` for the commuting address calculation. The phase calculation always uses the global address, so the grouping does not alter the tree or its twiddles.

For depths 16, 18, 20 and 22, the WebGPU suffixes `@gpu` and `@host`
request the radix selected by Fe CTFE using the Radeon 780M device span or
elapsed time. The native `resident.rs` fixture accepts `planned` after the
shader directory to request the RTX 5090 profile. In each case the host
reads the selected radix from the table before dispatch and does not
overwrite it. The costs are recorded medians for one submission, in ns.
The profile inputs are full-transform costs at one, two and four layers
per dispatch. A zero marks missing evidence. Capacity and divisibility
filter candidates before ranking. These are explicit hardware fixtures,
with no runtime device detection or claim that a choice stays optimal.

## Composing passes with a fixed exchange type

A schedule is a path from boundary 0 to D. An edge of width w composes
the next w layers and returns the same canonical buffer representation.
The additive model charges the measured interval plus a boundary cost
between edges. The rule assumes execution of a pure transform on private
buffers. Effects, changed layouts or residency constraints require more
state than a layer index. Do not combine profiles across such boundaries.

The Fe planner stores the best continuation at each boundary. It considers
D times K candidates, with K the number of widths, and uses two arrays of
D words each. The 16-layer experiment has 48 candidate positions, 44
measured intervals and 4,930 full covers. Fe CTFE does no enumeration.
The separate Python oracle enumerates every path and verifies the choice.

For calibration, use check.js with scaling and resident set to true.
Record cal-W-R.json for each width W in 1, 2, 4 and offset R from zero
through W-1. Suffix the shader name with @s followed by R ones, as many
W digits as fit, then enough ones to finish at depth 16. Run ten measured
rounds and one warmup. Run intervals.py on the directory of receipts.
The median of per-run inter-pass gap estimates was 23,642 ns. The
alternative 7,500 ns is hypothetical. The @measured and @sensitivity
commands return packed CTFE choices through the same setup stage.
Save those receipts as interval-measured.json and interval-sensitivity.json
and rerun the oracle. Test the resulting schedules on varied inputs with
scaling false. The diagnostic runner checks every output and every fault.

## Observe a selected cut at execution

Run `cargo test --locked --profile test-release -p fe-gpu --test shapes_matrix witnessed_cuts -- --nocapture` with software Vulkan (llvmpipe). Five generated entries specialize the same 16-point bush. Three more select a decomposition at compile time. CTFE first asks the [arithmetic provider](../arithmetic/src/lib.fe) which implementation fits each width. With 24 words the faster limb implementation fits both. In synthetic work units each single costs 4. A joined pair costs 11 for the first or middle pair and 7 for the last pair. Relative to the earlier two-layer model this adds one unit per layer to every path. Publishing an interior result costs one extra unit. The latter is a synthetic extension of the [two-way model](https://github.com/fe-lang/sonatina-verification/blob/ae289d2901a1506938e2b80a93e44dbc114da61d/docs/notes/fe-scheduling.md). The planner searches all four layers. Its packed recipe has two bits per starting layer. Zero forbids entry, one runs a single layer, two fuses a pair privately and three also publishes the interior result.

| Entry | Boundary price | Reader obligations | Expected completed layers |
|---|---:|---|---|
| split16 | 3 | None, tie favors split | 1, 2, 4 |
| private16 | 4 | None | 2, 4 |
| observed16 | 5 | Requires a separate pass result | 1, 2, 4 |
| publish16 | 5 | Can consume a copy alongside the second result | 2, 4 |
| middle16 | 7 | Requires boundaries after one and three and a copy after two | 1, 3, 4 |
| left16 | 4 | Final only, expensive early phases | 2, 4 |
| right16 | 4 | Final only, expensive late phases | 2, 4 |
| hybrid16 | 4 | Final only, expensive central phase | 2, 4 |
| guarded16 | 4 | Same prices as right16, bush snapshot at two | 2, 4 |

All entries except middle16 use 24 words. The middle16 entry gets 20, so the middle pair needs the five-word serial provider for each of its four live values. Its price becomes 13 before publication. The two singles still use the six-word limb provider. All entries exchange canonical field words, so a provider switch requires no rescaling. These budgets test composition and are not measured register counts. The native test `arithmetic_under_observation` enumerates five partitions and both provider choices at every pass for 16 budgets, nine boundary prices and four consumer profiles.

The caller binds separate input and output buffers. One command word gives the starting layer. Words 0 through 15 of the output hold the next state, 16 through 31 hold the optional interior copy, 32 gives the next layer and 33 is a guard. A successful completion status is required before reading any result. The test follows the returned layer, checks every published value, checks untouched words and compares the final vector with a direct integer transform. This is a diagnostic protocol. It does not check arbitrary runtime aliasing or prove that the device compiler kept intermediate values in registers.

For a hardware WebGPU check set `FE_GPU_OUT_DIR` to an absolute output directory for the Rust test. Load [check-cuts.js](check-cuts.js) in a secure browser context and pass `checkCuts` an object mapping each entry name above to its emitted WGSL source string. The test requires a hardware adapter. It follows the completed layers for all sixteen impulses and one mixed vector. After one, two or four layers of this bush, each consecutive group of 2, 4 or 16 words is the transform of a strided subsequence. At layer three the eight-point sums also carry the outer phase determined by the remaining input digit and the two low frequency bits. The browser evaluates those sums directly with BigInt and checks the optional publication separately. Readback after every pass makes this a correctness test only.

### Planning with observers

For a pass starting at i and ending just before e, a reader of layer e−1 receives the normal output. Each visible layer from i through e−2 must admit a separate publication. The planner maintains the nearest mandatory cut while scanning backwards and a suffix sum of publication costs. Subtracting the suffix at e−1 from the suffix at i charges the interior exactly once. The rest of the objective is the offered price, the next boundary if present and the optimal suffix at e. Shorter first widths win ties. Search takes O(D K) work and O(D) additional storage for D layers and K candidate widths.

The external representation must be common to every pass. An offered kernel must support all its promised publications together. The caller supplies disjoint buffers and keeps the published results available until their readers finish. The model does not price overlapping execution. The Fe test `observed_covers` independently enumerates all eight partitions of four layers for all 27 interior reader patterns at six prices and compares feasibility, work, cuts and copies. It also rejects a mandatory boundary with no split implementation.

[Readers.lean](Readers.lean) checks that the distance to a mandatory boundary characterizes legal interiors and that subtracting suffix prices charges exactly the interior copies. It also proves a conditional optimality rule for paths. Every offered edge must satisfy the Bellman inequality, and the selected path must take equality at every step. This proof does not establish those premises for generated Fe code. Run `lean Readers.lean` with Lean 4.35 and Std.

### Compose output requirements before choosing a placement

A consumer asks for an immutable snapshot or for a result before the next layer starts. `together` joins demands for matching logical outputs. It is associative, commutative and idempotent. Keeping the stronger requirement preserves both consumers. Only the underlying publication can be shared. Their identities, completion notifications, cancellation and lease release remain separate runtime responsibilities. Inputs to the join must denote the same producer occurrence, encoding and lifetime.

The 16-point entries exercise two consumers with equal requests, two with different deadlines, and three requesting different layers. The provider offers an extra output slot for one interior copy per pair. The 65,536-point entry instead offers no interior copies. A snapshot request therefore forces a boundary. Try `check({'b65536@measured': code, 'b65536@exposed': code}, 65536, 2, false, true)` in the browser fixture with the emitted shader source. It compares all final words with independent reference transforms and checks the first publication against every input pair. The extra copy makes this a correctness comparison.

The observation model describes one part of an actor contract. It makes no assumption that an actor owns a worker or workgroup. It assumes a pass result is available at its logical boundary. A runtime promising an early consumer must enforce that order at launch. The resident browser test requests only a snapshot, with no CPU callback between passes.

### Two browser workers

Load check.js and [check-workers.js](check-workers.js) together, then call `await checkWorkers(code)` with the generated b65536 shader in a WebGPU-capable secure context that permits blob workers. Two diagnostic JavaScript workers talk directly over a MessageChannel. The CPU worker transfers the input, calculates an independent reference, checks the request identity and verifies every returned coefficient and requested snapshot. The GPU worker runs one request at a time using the Fe-selected schedule. Each run currently opens and destroys a device. This tests transfer and publication semantics only. It does not measure throughput, implement an actor runtime or exercise generated Web IDL.

### Select a decomposition independently of pass widths

The shape objective charges a synthetic layer price per nonidentity phase. The generic [association planner](../../../ingots/parallel_plan/src/association.fe) compares every split of every contiguous interval of radix-two leaves. A join contributes one layer. The number of slots with both local digits nonzero is `(prefix - before) * (suffix - after)`. A parent can price a split using its interval and cut. Keeping just the cheapest child is sound when the child implementations present the same interface and costs add. Fusion is independent of this price, so the planner solves for cuts once.

Prices [0,5,2,1] select left nesting and [0,1,2,5] select right nesting. Prices [0,1,5,2] select the hybrid (x ((x x) x)). Reversing the three interior prices selects its mirror. The native oracle enumerates all five trees for 64 price vectors and five observation settings. It computes phases slot by slot.

At 65,536 points the compile-time search checks 680 splits across 16 leaves. Repeating [0,1,5,2] selects four copies of the hybrid, associated to the right. A static assertion compares all layers against the type-level composition. Run `lean Association.lean` here to check that this tree attains 638976 and every tree costs at least that much. The proof uses native_decide for the finite interval inequalities. It covers the mathematical model. The measured GPU profile still chooses among three calibrated trees.

A consumer observing the second bush result changes which decompositions are eligible. For example, after the second layer the right-associated value at position i differs from the bush value by the factor ω raised to floor(i/4) times (i mod 2), even though final coefficients agree. The planner conservatively requires equal phase actions through the last observed interior layer. At the second price profile that excludes right nesting and selects the bush, at three extra work units. This criterion suffices for the fixed binary family. It may reject equivalent implementations that cancel earlier differences before an observation.

### Pricing associations on WebGPU

The experimental `fit65536` entry uses Fe CTFE to choose among all 16-leaf associations for eight fixed two-layer passes. The opening pass has a specialized implementation when the first two leaves are siblings. Charge the observed difference for losing it. For each later pair fit a nonnegative price per nonidentity phase, common to both layers in the pair. Dropping the intercept is sound for ranking under this fixed partition because every candidate executes each pass once. The resulting score is relative and cannot price a different partition. Keep the calibrated three-tree selector and the cooperative schedules separate.

To reproduce the experiment, export the WGSL with `FE_GPU_OUT_DIR` set and run `cargo test --locked --profile test-release -p fe-gpu --test shapes_matrix compact_ntt -- --exact --nocapture`. Load check.js on a secure page with WebGPU timestamps. Pass the WGSL sources keyed by filename stem to `compareAssociations(shaders, reverse)`. Include b65536, l65536, r65536, zig65536 and zag65536. Save the returned JSON once with reverse false and once with true. Repeat with fit65536 added for validation. The fixture rotates order, compares every output against a BigInt transform, and checks the fault and guard after each pass.

Run `python3 association_report.py forward.json reverse.json fit-forward.json fit-reverse.json`. The first two files suffice to regenerate the prices. The script uses only bush, left and right for training. It checks its lane estimates against explicit slot enumeration, fits per-position slopes to median times in each order, averages the slopes and clips at zero. It also reports a separate common-slope diagnostic on the two withheld hybrids. An independent recursive search returns the cost and parenthesization, preferring the earliest cut on ties. The Fe fixture checks both the score and the layers against the corresponding structural type.

On Slab Chromium AMD RDNA 3 each row below gives forward and reverse medians for 30 warm transforms in each order. GPU time sums pass timestamps. Span includes inter-pass commands. Wall time covers input upload through output mapping with resident pipelines and twiddle tables. It excludes compilation, table setup and CPU verification.

| Shape | GPU µs | Span µs | Wall ms |
|---|---|---|---|
| Bush | 350.80 / 350.96 | 513.30 / 514.30 | 3.65 / 4.15 |
| Left | 354.12 / 355.47 | 516.57 / 518.65 | 3.55 / 4.20 |
| Right | 376.97 / 377.81 | 539.87 / 541.58 | 3.70 / 4.10 |
| Zig | 369.11 / 369.27 | 532.50 / 532.54 | 3.65 / 4.20 |
| Zag | 369.41 / 369.37 | 531.92 / 532.56 | 3.60 / 3.95 |
| Measured choice | 355.29 / 355.05 | 517.39 / 518.51 | 3.60 / 4.15 |

The opening specialization saved about 25 µs in calibration. On the withheld hybrids the common scalar phase price cut mean absolute pass error from 1.64 / 1.73 µs to 0.78 / 1.06 µs. Charging whole groups of 32 or 64 lanes made predictions worse. These are hypothetical lane groupings. The experiment does not identify hardware wave width.

The per-position model assigned zero marginal cost to passes two and three. On validation the selected tree spent 54.20 / 54.70 µs in pass two against 50.23 / 50.15 for bush. Its paired median total deficit was 4.39 / 4.03 µs. This is evidence against promoting the profile. A stronger model needs more independent training shapes at those positions.

### Training with repeated blocks

To vary the two underdetermined prices, compose blocks of three through six leaves on the right. Within each block choose left or right association. A short tail follows the same convention. Fe generates eight entries from the type-level shapes and checks each layer against the digit formula. The compiler projects the chosen constant row before shader emission. The GPU test rejects an entry that still carries all eight rows.

Run the same exporter with the `association_blocks` test in addition to `compact_ntt`. Run `compareBlocks(shaders, reverse)` for each order with the eight WGSL strings keyed by block0 through block7. These are the only training inputs. For validation run `compareAssociations` in both orders with the six previous entries and trained65536. Replay the four JSON logs with the command below.

```sh
python3 association_report.py --blocks blocks.json blocks-reversed.json validation.json validation-reversed.json
lean Association.lean
```

The report checks phase counts against explicit slots, derives the opening penalty and seven slopes, and independently reconstructs the optimum. The Fe static assertions check the whole layer witness against BlockTree. Lean checks that the tree attains 74,185,864 relative picoseconds and proves a lower bound for every association under this profile. The fitted constants are inputs to that proof. A different device or session can produce different prices.

Slab Chromium AMD RDNA 3, fixed two-layer passes, 24 warm rounds per training shape and 30 per validation shape in each order. The paired median improvement over bush was 18.25 / 13.21 µs. The selected tree won 27 / 30 and 26 / 30 paired rounds. Its second pass still cost more than bush. The third and fifth passes accounted for most of the saving.

| Withheld comparison | GPU µs | Span µs | Wall ms |
|---|---|---|---|
| Bush | 385.30 / 381.60 | 545.00 / 539.79 | 3.25 / 3.00 |
| Previous fit | 385.20 / 383.04 | 544.48 / 536.75 | 3.15 / 3.00 |
| Block fit | 367.15 / 366.73 | 525.83 / 524.04 | 3.20 / 3.00 |

A replay with just these three entries and 60 warm rounds gave 368.35 / 368.47 µs for the block fit versus 387.35 / 384.60 for bush. All six prior validation shaders were byte-identical across sessions, yet the earlier bush medians were around 351 µs. Compare within a run. A separate interleaved check of the projection optimization alone gave mixed timing changes, including variation on an unchanged control. The smaller emitted programs are verified. The timing evidence supports neither a general compiler speedup nor a browser round-trip win. This experiment leaves the cooperative profile unchanged.

The native basis test checks the phase relation, final coefficients and a distinguishing intermediate. The browser uses direct sums with the residual phase and compares every slot at each completed cut. The shader takes only the projected layer table and scalar schedule. CTFE work scores use u64 and stay on the host.

### Joint association and cooperative fusion

For this experiment a pass owns one, two or seven binary layers. Seven uses four 128-point tiles per workgroup. With at most four passes there are nine covers of sixteen layers. Requiring a first-layer snapshot leaves three. That layer has no phase, so every tree supplies the same values. A reader at a later boundary would also constrain the tree.

Fe enumerates legal covers with `parallel_plan::frontier::covers`. Each sets an intercept and a price per nonidentity phase for each of its intervals. Only an opening of width two can claim the specialized pair price. `joint_candidate` solves a new association problem for each cover. The private shader and the cooperative round derive their layer descriptors and bit masks from the same selected tree. The setup command 0xfffffff6 on these two experimental entries returns the packed cover via the existing setup buffer.

**Why the association search is linear.** A split k of leaves [i,j) has (2^k − 2^i)(2^(16−k) − 2^(16−j)) nonidentity phases. Expand the product. Each pair of leaves p < q contributes weight 2^p × 2^(15−q) at its unique separating split. That split must lie in (p,q]. The min-Cartesian tree on the gap prices puts a cheapest gap in that interval at the pair's least common ancestor. It achieves all pairwise lower bounds at once. A monotone stack builds the tree in one pass, keeping earlier gaps on ties.

The opening specialization adds one exception. Compare the unconstrained optimum, paying the penalty if necessary, with the best tree in which leaves zero and one are siblings. Giving gap one a key above every other key forces those siblings while leaving the other pairs free to choose the cheapest remaining gap. Charge the true price for the forced pair. Neither shortcut assumes that the general cubic solver works within a combined CTFE budget. Nine cubic searches together exceeded that budget here. Native tests compare both algorithms on all nine covers, plus 256 small pricing cases. The library checks every separating gap for 243 six-leaf profiles.

Lean checks the local rotation inequality for arbitrary depths. For this device profile it independently enumerates the covers and checks interval lower bounds for every allowed split, plus witnesses attaining both optima. The prices, geometry and reader contract are inputs. This proves optimality in the model and leaves physical performance to measurement.

**Replay.** Export shaders for the three Rust tests `association_blocks`, `compact_ntt` and `cooperative_tile` with the same FE_GPU_OUT_DIR. Load check.js on a secure WebGPU page with timestamps. Key the WGSL strings by file stem. The original and reversed orders use suffixes f and r. Save each returned object as JSON under the indicated name.

1. Call `calibrateJoint(shaders, cover, reverse)` for each cover in 277, 1177, 727, 1717, 7117, 7171, 1771, 7711, 772 as a string. Reverse the list on the second sweep. Save joint-277f.json etc. Eight block shapes train each pass. The report pools identical intervals, fits nonnegative slopes and uses the median inter-pass gap from runs without publication. Snapshot copy time is common to mandatory publication and omitted from ranking.
2. Run `python3 -B joint_report.py LOGS` to regenerate the prices and independent cubic optimum. The checked-in calibration selects 277 for final-only (289934133 ps) and 1717 for a snapshot (322139168 ps).
3. Run `validateJoint(shaders, visible, control, reverse)` for each order and visibility, using the corresponding control string from step 2. Save joint-privatef.json, joint-publishf.json and the r counterparts. Validation reads the selected cover from Fe. Run `python3 -B joint_report.py LOGS --validate`, `python3 -B joint_access.py LOGS SHADERS` and `lean Association.lean`. The access check expects the exported WGSL strings in their original files.

**Slab Chromium, AMD RDNA 3.** All 1,872 calibration and 592 validation transforms matched the BigInt reference, including intermediate coefficients when requested. Warm medians below use 36 rounds per order. Both selectors chose the same pass widths. Replaying one choice at a time isolates the loss to association.

| Reader | Shape | GPU µs | Span µs | Wall ms |
|---|---|---|---|---|
| Final | Bush | 243.32 / 243.22 | 280.45 / 280.47 | 4.15 / 4.25 |
| Final | Joint | 266.56 / 269.33 | 303.47 / 306.42 | 4.00 / 4.20 |
| First and final | Bush | 273.19 / 271.15 | 354.32 / 348.39 | 3.90 / 3.75 |
| First and final | Joint | 290.22 / 289.70 | 370.96 / 368.89 | 4.00 / 3.55 |

For the snapshot path the two trees had exactly 196,864 nonidentity phases in each cooperative pass. On the first pass the selected tree touched fewer distinct table words within groups of 32 invocations, yet required 10,240 groups with a nonidentity operand against 7,680. An exploratory fit with active groups reduced mean absolute error from 4.75 to 2.62 µs over eight observations. The final private exchange still missed by 14.33 µs. These counts model the emitted address pattern. No hardware counters were collected. Keep the bush default. A group-sensitive price needs its own optimization argument because the charge can depend on the whole local interval.

### Cooperative exchange experiment

Run the compact native tests including `tile_round_contract` and the GPU
`shapes_matrix` tests filtered to `cooperative`. Set `FE_GPU_OUT_DIR` to an
output directory to collect `tile128.wgsl`. For a hardware check on a secure
WebGPU page load `check.js` and `check-tile.js` into the same scope and call
`await checkTile(shaderText)` with the emitted source. This external fixture
checks every basis vector, three dense inputs, an output guard and two short
bindings against independent arithmetic and expected fault behavior.

The Fe lane function returns two values and two gather ports. The experimental
WGSL emitter owns scratch, uniform barriers and publication. Dispatch one
64-lane workgroup per independent 128-point transform with disjoint bindings
and a cleared status word. Discard the whole result on any error. The emitter
does not specify priority between simultaneous faults. This test does not
change the planner for larger transforms.

### Seven-layer regions of the 65,536-point bush

The cooperative profile uses measured AMD RDNA 3 costs for widths 1, 2
and 7. CTFE checks that two width-2 passes including the extra boundary
cost less than width 4 at every legal position. The original profile retains
1, 2 and 4. Successive two-bit tags, least significant first, select a
one-based candidate index. The browser consumes the cuts computed by Fe.

Run the full GPU shapes_matrix test with FE_GPU_OUT_DIR set. On a secure
WebGPU page with timestamp queries, load check.js. Supply the emitted
b65536.wgsl, digit.wgsl, cached.wgsl, cached2.wgsl and cached4.wgsl
as base, digit, cached, cached2 and cached4 strings.

```js
const programs = {"b65536@measured":base, "digit@measured":base, "cached4@measured":base}
const correctness = await check({...programs, "cached4@exposed":base,
    "digit@exposed":base, "b65536@exposed":base}, 65536, 2, false, true, null, {digit,cached4})
const timing = await check(programs, 65536, 42, false, true, null, {digit,cached4})
```

Save each returned object as JSON and run `python3 digit_report.py receipt.json`.
The checker independently enumerates legal covers including width 4, and
excludes round zero from timing. GPU span includes gaps between passes.
Host time includes upload, guards, submission and readback but excludes
pipeline creation, setup and CPU validation. The digit variant evaluates
powers on demand at exactly the cuts chosen for cached. The cached and
baseline variants read the same Fe-generated table format. Only the cached
lane declares ReadBuffer<2, u32>. The backend refuses invocation access,
writes and other slots for this lane.

Collect the current interval fixture with
`await calibrateLayouts(base,{cached,cached2,cached4},offset)` for
offsets 0, 2, 4, 6, 8 and 10. Save the results as tilecal0.json
through tilecal10.json using those even suffixes. Run
`python3 layout_report.py DIRECTORY` to reconstruct the private and
cooperative prices and the median gap. A second argument to
digit_report.py names that directory and checks that the medians
reproduce the embedded fixture. New runs will vary with device and load.
See ATTRIBUTION.md for the joint choice and its held-out comparison.

### Comparing cooperative Vulkan with native CUDA

Build resident.rs with Rust 2024, wgpu 29 and pollster. Export the shaders
from the full shapes_matrix tests to one directory. Supply that directory
as the first argument, then use cooperative-reverse and cooperative in
separate runs. Run the upstream sppark.cu fixture after each. Capture
stdout and stderr separately as rtx-cooperative-reverse.log and .err,
rtx-cooperative-reverse-cuda.log and .err, and the same names without
-reverse. Run `python3 resident_report.py DIRECTORY` on those files.

Both Fe runs compare the two-layer control with the Fe-generated tag
sequence. Label 7 identifies a schedule containing a seven-layer region.
The exact sequence appears on stderr. Before timing, the Vulkan fixture
checks a dense geometric series by multiplying each output by its
denominator. Both fixtures then check a perturbed vector in round zero
and all coefficients of ten timed all-ones transforms. Both use forward,
natural-order BabyBear transforms. Timestamps span the device transform
and host times span upload through readback. Host synchronization and
fault reporting differ. Timings exclude setup and reference checks.

At depth 16 the measured AMD profile is reused unchanged on NVIDIA.
At depth 22 the planner assigns unit cost to every legal pass as a
minimum-pass experiment.

### Native placement calibration

Run resident with the shader directory and `calibrate`. Save stdout as
cost-rtx.log. For each width 1, 2, 4 and 7 the probe runs every offset
modulo that width, filling the ends with singles. Each full transform has
a dense geometric check, a perturbed warmup and ten timed trials. Two
timestamps per pass yield execution and the preceding gap. The probe
checks every output. Discard a log if the executable fails.

Run `python3 native_costs.py cost-rtx.log` to reconstruct the price rows
and the median inter-pass gap. The Fe RTX16 and RTX22 fixtures feed these
costs to the same reader-aware CTFE planner used for the browser.
The native profile encodes up to ten literal three-bit widths in a u32.
Fe checks the bound. The host copies the radix when ordinary widths
change within a transform. This supports mixed widths.
Calibration timestamps perturb execution and the model
assumes a constant boundary penalty. Check the choice in a separate run.

Repeat the comparison above with native and native-reverse instead of
cooperative and cooperative-reverse. Name the logs rtx-native and
rtx-native-reverse with corresponding -cuda files. Run
`python3 resident_report.py DIRECTORY native` to compare prices with the
fixture, enumerate every cover, verify the emitted paths and summarize
the trials. Use the original calibration log for fixture verification.

An optional third argument `poll` yields the CPU between nonblocking
device polls while waiting for readback. The default waits in wgpu.
Native modes emit host rows on stderr with milliseconds for upload and
encoding, submission, and mapping through readback. Active polling is
a diagnostic with CPU cost and a ten-second timeout.

For the host comparison use both native modes with each of wait and poll
as the third argument. Save the streams as host-MODE-WAIT.log and
host-MODE-WAIT.err. Run `python3 resident_report.py DIRECTORY host`.
The host interval ends when the mapped range is available. CPU checking
and a copy into application-owned memory are excluded.

### Querying the executed 65,536-point graph

Build this ingot with a Wasm-enabled Fe compiler using
`fe build --backend wasm -O 2 --emit wasm --out-dir DIR .`.
The scalar export `graph_word(command, schedule, depth, index, field)` reads
one field of a butterfly on demand. The inputs and result are u32. Use the
command sent to the GPU and the raw schedule word read back during setup,
recorded in each browser receipt. The view and GPU entry share
`browser_schedule` and B65536. A mismatch, zero or unknown schedule,
out-of-range depth, butterfly or field returns 0xffffffff. The caller
must separately check completion, shader identity and status before
showing a result. A schedule word alone cannot attest that a run completed.

| Fields | Meaning |
|---|---|
| 0, 1 | Input slots at this layer |
| 2, 3 | Sum and difference destinations |
| 4, 5 | Exponents of the primitive 65,536th root for each input |
| 6, 7, 8 | Zero-based pass number, first layer and width |
| 9, 10 | Region and local butterfly within the pass |
| 11, 12 | Outer replication factors before and after the split |

Depth ranges from 0 through 15. Index ranges from 0 through 32,767.
For a seven-layer region field 9 is the workgroup and field 10 is its
lane. For private regions field 9 is the invocation and field 10 is
its local butterfly. The two cooperative twiddle providers share a
logical graph. The host retains their distinct pipeline identities.

Load check-graph.js alongside check.js and run
`await checkGraph(wasmBytes, correctness)` with the six-profile receipt
above. A true third argument checks every node. The JavaScript verifier
reconstructs the tree independently by halving intervals. It is test
infrastructure. The generated browser bridge and Orbit deployment remain
separate integration work.

### Interactive local diagnostic

Build the Wasm ingot and export the shapes_matrix shaders to the same
directory, including `association_blocks` and `compact_ntt_products`. From this directory
run `node preview.mjs DIR DIR/index.html`. Keep the source template
`preview.html` intact.
Open the single file in Chromium with WebGPU enabled.
Use localhost if the browser restricts WebGPU on files. The page needs no
network assets. It runs seven profiles on three inputs and validates each
output before allowing navigation. Select a schedule, type a butterfly
index or follow a port to a neighboring layer. The snapshot options
require an additional visible result after the first layer.

The first two options run the active-group trees. Select the cooperative
bush option with the same snapshot setting to compare weights without
changing the pass boundaries. The packager checks all 16 layer
descriptors against the Wasm graph and compares the cooperative
mask table with those descriptors. The setup query asks each specialized
kernel for its own cover. Its browser profile ID stays separate from
that query, since multiple kernels implement the same operation.

Under **How the factors fit together**, each column is one radix-two
factor. Each bar spans the factors combined at a layer. Choose a bar
to select that layer at the same butterfly index. Layer 1 has no join.
For example, try layer 9 at index 137, then switch between Active lanes
and Cooperative. Both runs group the layers as 2 + 7 + 7. Their trees
give different weights to the butterfly inputs.

The active-lane profiles also show how Fe chose each split. The library
function `parallel_plan::association::analyze` returns the chosen tree
and every interval's best score. For the chosen cover, Fe CTFE ranks
the other splits of each selected interval with their own best children.
Only the alternative cut, rounded saving and exact tie flag are needed
by the renderer. An estimate fixes the passes and excludes their common
overhead. Comparing the two splits is a model prediction. It does not
time a single butterfly.

The launch certificate reads every displayed interval and layer number.
For the active-lane options it also reads each alternative from the
rendered text. Association.lean reconstructs the ranking by sorting all
legal splits of each interval by cost and then position. BrowserPlans
checks the extracted rows against that ranking with Lean native_decide,
which trusts Lean's native evaluator.

The comparison below the graph is a separate batch of 65 length-16
cyclic products. The Fe compiler ranks four full programs using median
GPU timestamps from [product-profile.json](product-profile.json).
This AMD RDNA 3 sample uses one warm-up and 20 alternating rounds of
`checkProducts(shaders, null, 20)`. Round each median to the nearest
nanosecond, with halves rounded up. Supply the four medians in table
order to `PRODUCT_NS`. The export checks all four measured WGSL hashes,
the exact prices rendered by Fe, the selected index and the specialized
shader body. A changed kernel requires new measurements. The measured
price includes both forward transforms, pointwise multiplication and
the inverse. It excludes compilation, transfers and CPU verification.

On each page load the visitor's GPU executes only the selected product
variant after the 109 transform submissions. Fe supplies the two inputs,
emits the upload, binding and pass requests, and checks every coefficient
by direct cyclic convolution in Wasm. The product has two workgroups,
one inactive tail and a guard word. Navigation and the comparison become
available only after successful device retirement. The seven transform
profiles keep their own independent measurements and checks.

In a seven-layer pass, **Inside the workgroup** follows the two inputs
of the selected butterfly. The first round loads from the pass buffer.
Later rounds use the same Fe `source_word` function as the shader to
identify the previous sum or difference, the physical writer lane and
the workgroup scratch address. Click a word to navigate to its writer.
The addresses describe the verified plan. No per-lane values are captured
during execution. In particular the RTX profile executes its schedule
using the local browser kernel with its own workgroup layout.

The Fe graph_event export emits the index, a status line and a bounded ASCII fragment through the Wasm
log effect. It owns the pass grouping, labels, SVG and destination links.
The preview shell supplies styling and DOM events. The Fe generator emits
five Wasm entries. Four combine placement and observation. The fifth
replays the shape and schedule selected under the native RTX 5090 prices
on the local WebGPU adapter. It uses both generated winner shaders and
the native three-bit width encoding. Replay makes no claim that this is
the fastest plan for the browser.
Each closes over its CTFE plan. The startup call returns a setup command,
element count, workgroup count and number of passes. For each pass Fe checks
the returned schedule, previous status, guard and pass range before emitting
eight words in order: first layer, width, pipeline, workgroup count, source,
destination, radix and publication. A publication of 1 means the first-layer
snapshot and 2 means the final transform. Zero keeps the value private.

The preview uses the [generated WebGPU bindings](../../webidl-catalog/README.md)
directly. Packaging checks the table against the methods requested by
launch.js. Fe supplies three inputs, controls the command stream and
checks readbacks before navigation. The JavaScript client still selects
descriptor arguments and awaits replies. This diagnostic
does not implement the full shared protocol. Keep it out of Orbit.

On a secure test page call checkPreview(html) and checkRefusal(html) from
check-preview.js for the two viewport sizes and injected failures.
The navigation check follows both inputs at indices 0, 137 and 32767,
checking the writer and returning via the corresponding output port.
Run `checkExchange(html)` separately to check both cooperative shaders
against division-based reconstruction on the GPU. The negative controls
swap two in-range ports at lane 27 in round four, undoing the swap
before the loads so only the extra route check can detect it.
Run `node check-launch.mjs MODULE.wasm RECEIPT.json` with a recent
six-profile check.js receipt to compare the generated launch records
against independently decoded hardware schedules. It also checks every
output against the BigInt reference, then corrupts and shortens each
readback. Neither check.js nor check-launch.mjs ships in the preview.

### Replaying the graph and placement proofs

From this directory, with Lean 4.35 and a writable scratch directory:

```sh
lean Layer.lean
lean -o "$scratch/Readers.olean" Readers.lean
lean -o "$scratch/Association.olean" Association.lean
LEAN_PATH="$scratch" lean verification/BrowserPlans.lean
```

Layer.graphToKernel and kernelToGraph show that the graph's region and
local coordinates invert the slot embedding. sourceDecode reduces the
shift and mask expression for a scratch read to a producer and output
port. tileAtCut proves equality of values after every round for any pure
butterfly family, including ones that depend on the global lower input
index. tileResult specializes the final observation to the write address.
Use depth 6 for 64 lanes, 128 words and seven rounds. These laws concern
natural indices and completed snapshots. Device synchronization, fault
handling, compiler correctness and the field transform itself have separate
obligations.

The original five BrowserPlans certificates check all eight launch fields, including
the requested first-layer publication, and prove minimum modeled cost under
the supplied prices. For the RTX replay the certificate checks the bush
trace and lower bounds for both other shapes after charging outgoing
gaps to nonfinal passes. Selection of the bush is checked against the
recorded Fe assertion by the generator. The lower bound ranges over all legal widths,
including the four-layer option pruned in the cooperative profile.
The proofs use kernel reduction. Each example also checks rejection of an
incorrect publication and of an overstated lower bound. These results do
not establish which schedule is fastest on another device.

To refresh the evidence, run tracePreview(html) from check-preview.js on
a secure WebGPU test page and save the returned object as JSON. The test
instruments a temporary copy of the local preview. It records binding
identities, parameter writes, dispatch extents and publication choices
after a successful readback. Run the following with the same Wasm file
used to package the page.

```sh
node check-launch.mjs MODULE.wasm RECEIPT.json --exhaustive
node launch-certificate.mjs MODULE.wasm RECEIPT.json > "$scratch/Replay.lean"
LEAN_PATH="$scratch" lean "$scratch/Replay.lean"
```

The generator compares the trace for each of three inputs with a fresh
call to each Wasm export. Lean checks the resulting concrete data against
the model. Receipt collection and extraction from Fe source are outside
the proof. The fixture records SHA-256 hashes for the Wasm, receipt and
compact src/lib.fe. Run the differential checker separately for output
arithmetic and malformed responses.

The exhaustive check uses all 32,768 butterfly positions at each of
16 layers in each of seven profiles. It reconstructs input and output
indices, phases, region and local coordinates from the two active-group
shape witnesses or by halving the interval for the balanced profiles. It compares the dispatch fields with the captured WebGPU
trace. A mismatch in any of the 19 fields fails the check.

The certificate generator also checks that all butterflies in one
layer report the same launch. Lean expands each checked launch into
one row per layer, retaining its pass number, and checks equality with
the rows obtained from the graph. The general layerCoverage theorem
derives the number of rows from a valid trace. A changed publication
flag must fail the equality even when the layer boundaries match.
The Wasm queries and trace acquisition remain external to Lean.

### Holding the pass boundaries fixed across shapes

Run the matrix with FE_GPU_OUT_DIR set, then run the native fixture as
`resident "$FE_GPU_OUT_DIR" shapes poll`. This uses the 16-layer bush,
left power and right power with the same BabyBear table provider. Each
shape gets eight pairs and the same native CTFE plan (7 + 7 + 2).
The latter reuses bush prices as a control. It makes no claim about the
optimal partition for either power. Only the final vector is observable.
Changing shape may change an intermediate vector.

On a shared RTX 5090, ten timed repetitions after the dense and edited
input checks gave these medians in microseconds. Host time includes
encoding, submission and polled readback with pipelines and tables ready.

| Shape | Pairs GPU | Cooperative GPU | Pairs host | Cooperative host |
| --- | ---: | ---: | ---: | ---: |
| Bush | 79.20 | 27.57 | 318.05 | 202.33 |
| Left | 78.64 | 27.73 | 303.14 | 271.10 |
| Right | 79.78 | 31.74 | 323.80 | 204.38 |

The runs used fixed order. Repeat in alternating order before ranking
shapes. All six cases checked every output against independent formulas.

### Selecting both shape and pass boundaries at compile time

Run `resident "$FE_GPU_OUT_DIR" price-shapes poll > price-shapes.log`,
then `python3 shape_costs.py price-shapes.log`. The output replaces the
generated block from PRICE_B through the WINNER.tree assertion in src/lib.fe.
Rebuild the matrix and run `resident "$FE_GPU_OUT_DIR" winner poll`.
The generated win65536 and win_round functions consume the same Fe choice.
Keep the two shader files from the same build.

The fixture uses only a final reader. Per shape, 14 complete schedules
sample all 54 legal intervals of width 1, 2, 4 or 7. Fe minimizes the sum
of pass medians and the median gap following each nonfinal pass, grouped
by that pass’s width. The final pass incurs no outgoing gap.
Python independently enumerates 5,593 covers per shape and emits assertions
on the score, membership in the set of minimizing paths, and winning tree.
The packed native protocol supports at most ten passes and will reject a
longer winner at compile time. This limit applies to transporting a choice,
not to the search.

The original pooled-gap RTX 5090 model predicted 22,432 ns for bush, 22,528 ns for
left and 22,448 ns for right. Those differences are too small to establish
a hardware ranking. In particular the gap medians vary by up to 48 ns.
The predicted sums are estimates, not measured whole-transform timings.

A fresh winner run returned 2 + 7 + 7. Ten polled trials gave medians
of 25.44 µs on device and 268.81 µs through readback, versus 79.184 µs
and 484.62 µs for eight pairs in that run. Both checked every output.

### Checking the cost model against whole transforms

Use the same build and device as the calibration. Save the calibration
as price-shapes.log. Run these modes in separate processes.

```sh
for i in 0 1 2 3 4 5 6 7 8; do
    resident "$FE_GPU_OUT_DIR" "validate-$i" poll > "validate-$i.log" || exit 1
done
python3 validate_shapes.py .
resident "$FE_GPU_OUT_DIR" trace-shapes poll > trace-shapes.log
```

Validation rotates shapes and the three possible minimum-pass covers
independently. Every combination appears once at every position. The
harness checks a dense input and an edited input before ten timed trials
of each combination. The report takes the median of nine trial medians.
The separate trace inserts timestamps at every pass, which can perturb
timing. Use the validation runs for whole-transform comparisons.

On the first RTX 5090 sweep, ending with width 2 was slowest across
all three shapes. The original pooled model tied all three placements
on bush and left, and preferred the slowest one on right. The diagnostic
trace measured a median gap of 14.88 µs between widths 7 and 2 on bush,
versus 11.79 µs between 2 and 7. These timestamps include backend
scheduling effects and cannot isolate the cost of a hardware barrier.

The revised model uses the original calibration grouped by preceding
width. It can distinguish the final pass while retaining the same
additive search. It still ties 277 and 727 for these prices. The
three-digit labels spell out pass widths in execution order.

In a second sweep with the revised model frozen and block order reversed,
772 was fastest in zero of 27 shape-by-block comparisons. The median GPU
time across those comparisons was 25.472 µs for both 277 and 727, versus
27.600 µs for 772. Mean absolute error across nine shape/path medians
fell from 4.546 to 3.696 µs. This remains a ranking heuristic for this
device and workload. It overestimated all nine whole-transform medians.

### Generated compute-pass calls

The preview uses the Fe CTFE parser from examples/ctfe-lexer. The
BindPass generator in src/pass_encoder.fe consumes a reduced WebIDL
interface containing the four required operation signatures used here.
It flattens mixins, uses a non-null group and leaves offsets and extra
dimensions at their defaults. It generates typed Fe functions with an
explicit Log effect. Their bodies emit instructions for the host. This
is a closed subset with handwritten operation codecs. It does not parse
the full WebGPU specification.

The Fe encode_pass export selects a pipeline, binds data and status,
dispatches once and ends the pass. Pipeline and group slots refer only to
objects provided for that launch. Invalid pipeline or extent requests
produce no commands. The interpreter checks the slots and extent, and
requires exactly one dispatch with both bindings before submission.
The preview calls record_commands for the entire encoder lifetime.
CommandBindings generates createCommandEncoder, clearBuffer,
beginComputePass and finish from four reduced WebIDL signatures.
Fe validates the pipeline, extent and readback request before emitting
anything. Setup requires pipeline zero. The record is a four-word
prefix [5, 6, status slot, 7], eleven pass words, two or three five-word
copy records, then finish [8]. Both component exports remain available
for independent tests. The adapter checks the exact envelope, buffer
roles, offsets and lengths before submission. The negative cases include
clearing the wrong buffer, an early or missing finish, and a wrong
payload offset. The browser adapter retains object handles and performs
the actual WebGPU calls, promise delivery, event handling and DOM updates.
The actor lifetime protocol remains separate.

Run checkPreview, checkRefusal and tracePreview on the packaged HTML.
The refusal tests inject a duplicate dispatch, a missing dispatch and
a wrong group slot, each rejected before submission. Other cases check
GPU status, output guard and stale schedule handling. The certificate
generator also compares the encoder stream with the requested launch,
including setup, and checks rejection of invalid requests. Lean proves
the plan properties described above. The JS interpreter is outside the
proof.

### Generated allocation and readback

The Fe parser and BindBuffers generator in src/buffer_bridge.fe use the
descriptor form of GPUDevice.createBuffer and the explicit five-argument
form of GPUCommandEncoder.copyBufferToBuffer. GPUSize64 values here fit
within u32 because the arena is fixed at 65,536 elements. Descriptor
slots stand for resources in one profile only. Fe assigns six slots for
status, configuration, parameters, two alternating data buffers and
staging. Configuration has no copy-source permission.

Every pass copies status and guard into the first eight staging bytes.
Setup adds the four-byte schedule. A snapshot or final result adds the
complete vector. A private pass adds nothing. The interpreter checks
slot identity, permissions, alignment, bounds, guard location and
contiguous staging before queue submission. It awaits mapping and
unmaps after processing, then destroys the arena after the profile.
Device destruction covers exceptional exits.

The certificate generator exercises every valid copy layout and rejects
invalid destinations, publications and vector sizes. Browser tests check
actual allocation sizes and usage flags, inspect copy offsets and inject
malformed records. These are runtime checks outside the Lean schedule
proof. The generated bindings are a reduced WebIDL subset with explicit
codecs, not a general resource lifetime implementation.

### Serial queue and completion

The QueueBindings generator in src/queue_bridge.fe consumes reduced
signatures for submit, mapAsync and unmap. One command buffer is in
scope. Fe requests exactly 8 bytes for private passes, 12 for setup
and 262,152 for publication. The host interprets the commands, holds
the state word and awaits the browser promise. It maps only this range.

Even states starting at 2 are ready. Issue returns an odd ticket.
Only a matching completion emits unmap, including a matching failed
GPU result. Only verified success advances the state. Zero stops the
session. The final even state refuses to wrap. A rejected promise or
stale ticket aborts the run and the host destroys the device.

This assumes the host keeps the latest state and one outstanding
promise per arena. Tickets do not prevent a host from replaying an
old state word. Concurrent actors and device reuse require the wider
epoch and lease protocol. The native serial_queue test exercises 86
submissions. Wasm checks cover exhaustion, malformed ranges and stale
tickets. Browser instrumentation checks map ranges, release and early
termination. The Lean certificates still cover the launch plans only.

### Navigating the execution graph

Fe owns the cursor and transition function. The host retains the opaque
cursor word, forwards events and installs the returned frame. A layer
jump preserves the butterfly index. Following a port uses the selected
shape’s actual global slot. Switching profiles preserves the layer and
index and recalculates the corresponding invocation or workgroup. This
does not assert that intermediate values are equal between shapes.

Events 0 through 15 select a layer. Events 16 through 19 follow the two
inputs, sum and difference. Event 20 edits the index, 21 redisplays the
selection and 22 opens the view. Invalid cursors, stale schedules and
nonexistent neighbors return the failure sentinel with no frame.

The native round_trip_ports test follows both result ports at each
adjacent layer pair. Layer.followResult and Layer.followInput prove
the round trips of the mathematical slot maps, including the recovered
port. They do not prove the DOM adapter or the compiled Wasm. The
browser checks the initial cursor, invalid edits, schedule changes and
navigation in both directions at 360 and 900 pixels.

### Packaging the controls

The packager executes explorer_page in the digest-checked Wasm at
build time. Fe supplies the main element, options, event numbers,
input limits and help text. The byte strings for the option entry names
also generate the exported functions. The packager calls each entry
and rejects duplicate commands, unknown shader pairs and missing
profiles before writing HTML. The independent certificate generator
checks the exact seven expected option and entry combinations.

The HTML template supplies document metadata and CSS. The host still
installs listeners, delivers promises, creates browser objects and
interprets emitted GPU instructions. The preview remains a standalone
diagnostic with a fresh device session.

### Driving verification from completed requests

For each selected profile the host retains the queue state at entry.
The Fe profile_step export derives the number of successful submissions
from the difference between the current ready state and that base. It
first requests setup, then requests each pass of the CTFE cover on each
verification input. It signals a new upload only on the first pass of
an input. Completion requires the last verified reply. A pending state,
insufficient ticket space, a stale schedule, a fault or a changed guard
rejects the transition with no commands.

As with the queue bridge, the interpreter must retain the actual base
and latest state. This serial model does not allow interleaved clients
on the same arena. The Wasm checker tests each transition against the
recorded dispatches and injects invalid replies at every pass. The
browser trace checks upload order and vector identity separately.

### Scheduling independent profiles

The Fe scheduler consumes the submission counts of the seven CTFE plans,
including setup and every verification vector. Independent profiles
have separate writable resources and no intermediate publication to one
another. The only visible result is the complete verified page. Each
arena reserves 1,048,608 logical buffer bytes, excluding driver memory,
shared pipelines and Wasm storage. The preview offers 3 MiB. Two arenas
fit and three exceed the budget by 96 bytes.

For equal reservations and a fixed width, sort jobs by decreasing wait
count and group consecutive jobs. Among schedules with a join after each
group, this minimizes the sum of the maximum counts in each group.
The independent checker exhausts pairings, checks the exact admission
thresholds and rejects cross-profile tickets. The modeled critical path
falls from 109 to 61 waits. All 109 submissions still execute. This
model does not assert that GPU kernels execute simultaneously.

Each command owns a disjoint ticket range for one run. Fe checks the
base against the command. The host retains the latest state per arena
and consumes Wasm output synchronously before yielding. On failure it
drains the current group and suppresses publication and later groups.
No ticket range is reused before device destruction. This is a bounded
instance of independent work, without general actor cancellation,
persistent epochs or shared writable leases.

Run tracePreview(html) to check two in-flight maps and disjoint live
buffers, checkCrossed(html) to exchange both pending setup replies,
and checkRefusal(html) for isolated single-arena fault cases.
timeWaves(html) alternates budgets on fresh devices. The original five-profile browser
run measured 696.3 ms serial and 530.15 ms paired (four samples each,
median). This includes allocation, uploads, dispatch, mapping, CPU
verification and cleanup through the validation scope. It excludes
pipeline creation and rendering. These are page verification timings.

The active-group queue only needs the number of passes from each
search. Fe precomputes the queue order for either private length, then
selects by the winning count. All three-pass covers start with two or
seven layers, so the first-layer reader must use four passes. Static
assertions and the independent wave test check these interfaces. Asking
one constant to evaluate all seven inner searches exceeded the current
transitive CTFE budget.

### Comparing schedules in the explorer

Expand **How Fe chose the passes**. The browser profiles compare
cooperative and private execution with and without a snapshot. The
RTX replay compares the three shape decompositions under one native
price model. Each row uses the CTFE plan's packed path and total work.
The browser checks that the highlighted sequence matches the actual
launch trace. The active-group certificates compare launch geometry
with the corresponding cooperative trace, verify the graph projection
and check the displayed nanosecond estimate against the rounded
picosecond optimum in Association.lean. The other five profiles use
interval prices with independently checked lower bounds. The costs
are estimates under separate profiles. Comparing them across devices
does not measure a hardware speedup.

### Specializing the leading private pair

For a first cut with after = N/4 the first two layers are independent
four-point transforms at stride N/4. At depth zero the exponent is zero.
At depth one the low frequency bit multiplies the high bit of the
remaining input, scaled by N/4. The other input bits select replicas.
Fe evaluates the four-point shape's phase function at each local operand
and emits a multiplication only for the single nonzero exponent.
The normal setup table still supplies the fourth root. Other cuts,
including the right-associated first cut at 65,536, use the general loop.

Run the native compact tests including leading_pair_phase_law. Export
compact_ntt and cooperative_tile into one directory and run resident
with that directory followed by `winner poll`. Compare with 620b01d24b.
The [2,7,7] bush plan and cachedWin shader remain fixed for this test.
This compares execution of an existing plan without refitting its prices.

RTX 5090, 65,536 forward BabyBear values, medians of ten timed runs
after warmup. Each execution checked dense output and fault words.
Times in microseconds, in measurement order.

| Code | GPU | Host including readback |
|---|---:|---:|
| Original | 25.408 | 241.889 |
| Static register addresses alone (experimental) | 25.760 | 196.900 |
| Leading fourth root, direct specialization | 23.360 | 200.542 |
| Same specialization derived by Fe | 23.376 | 229.366 |
| Original repeated | 25.472 | 214.619 |

The direct and derived variants emitted identical winner WGSL. The
specialization saved about 8% of GPU time. Host variation exceeded the
device improvement. The extra path increased winner WGSL from 26,685
to 31,138 bytes. These figures exclude shader compilation.

### Bind groups in the browser bridge

The compact Fe client parses a reduced GPUDevice.createBindGroup
declaration at compile time. Its generated wrapper emits a result handle,
pipeline index, layout index, entry count and one arena slot per binding
in binding order. The descriptor supports whole storage buffers only.
The result handle is a bridge convention, outside the WebIDL arguments.

For each profile Fe builds two ping-pong groups for each pipeline,
one status group per pipeline and one setup group. The adapter checks
the seven handles and their resource roles before submitting work.
It resolves layouts and creates the actual WebGPU objects. JavaScript
still handles device and pipeline creation, promises and DOM events.

Run tracePreview to check the actual resources of all seven groups per
profile, including unused groups. checkRefusal covers duplicate handles,
missing groups, aliasing and incorrect parameter roles. The Node launch
certificate checks the complete descriptor stream before emitting the
Lean schedule certificate. The latter proves scheduling properties only.

### Pipeline compilation

Fe parses reduced WebIDL declarations for createShaderModule and
createComputePipelineAsync. Each request carries a source handle,
the corresponding module handle and a pipeline result slot. The
host supplies WGSL assets, automatic layout and the main entry point.
All eight transform requests are independent. The device and result slots are
local to one batch and are never reused for a retry.

Fe tracks the pending set in eight bits. Bit eight distinguishes a live
batch from terminal failure. Only the live empty set permits execution.
A mismatched source, duplicate completion or rejection invalidates the
whole batch. The adapter drains the promises before destroying the device.

The launch certificate script checks all 40,320 reply orders against the
built Wasm. checkCompilation in check-preview.js forces reverse delivery
of real browser results and checks that an injected rejection prevents
submission while all siblings retire. This addresses the fixed shader
family only. Device creation, actual API calls and promise transport
still use the JavaScript adapter.

### Device lifetime

The Fe device driver requests a default adapter and device, opens a
validation scope, runs the profiles, checks the scope and retires the
device. Its generated methods use the no-argument forms of the two
requests and the validation filter for the scope. The next request
depends on the previous result. A failed run still pops an open scope.
The failure bit survives cleanup and prevents publishing the receipt.
The browser adapter executes requests and retains the first exception.
An emergency release handles traps outside the Fe transition function.

Run checkDevice on the packed HTML. Its disposable frames cover a
missing adapter, device request rejection, scope setup failure, simulated
loss during a real map, a validation error after all submissions,
a secondary cleanup error and a successful run. The test counts device
releases and verifies that failed runs expose no controls or graph.
The loss test injects a notification without resetting the physical GPU.
No retry or recovery after actual driver loss has been demonstrated.

### Uploads on the serial driver

A successful profile_step appends queue writes after the two setup
words or ten transform words. The reduced GPUQueue.writeBuffer binding
emits the arena slot, byte offset, byte length and payload. Four bytes
denote a scalar. A whole vector denotes a verification input by index.
The adapter checks the complete batch before delivery. For each vector
browser_input fills a MemVec of u32 values and uses the shared wasm_words::WordSink effect.
Its Wasm provider calls env.receive_input(vector, address, count) once.
The manifest-generated host accepts exactly one reply for the pending input and copies the
aligned, in-bounds words before returning. Fe drops the vector on both
success and refusal. No view survives the call. The generated writeBuffer
method receives the prepared copy after the entire batch is ready. This prevents a malformed record from
causing partial writes. A browser exception during delivery can still
leave writes in the retiring arena.

tracePreview compares each write at the WebGPU boundary with the bound
buffers, launch extent and prior layer widths. Seven profiles produce 251
writes in 109 submissions. checkRefusal counts writes before rejecting
wrong roles, duplicates, omissions, offsets and vector identities. The
Node certificate checks each Wasm upload list against the recorded
schedule. Lean checks the schedule and register trace separately.

### Four-million-point placement sweep

The RTX 5090 profile now compares whole-path observations for private
22-layer transforms. INTERVAL22 retains the earlier additive fallback.
The candidate set includes all 40 schedules of at most five passes with
widths 1, 2, 4 or 7 and the six permutations of the previous private
control. This is a bounded search. It makes no optimality claim for
longer paths, other devices or intermediate publications.

Build resident.rs as above. Run the following modes with the same
shader directory. Save stdout and stderr as MODE.log and MODE.err,
then run `python3 sweep22.py DIRECTORY --fe` to regenerate OBSERVED22.
Prices are nanoseconds from both sweep orders. Fe validates the packed
widths and total depth, then picks the lowest nonzero price.

```sh
resident SHADERS sweep22 poll
resident SHADERS sweep22-reverse poll
```

For the three fastest paths, rotate each into every position in fresh
runs. The commands below use the original sweep ranking. Capture as
hold22-1 through hold22-3 and check with `sweep22.py DIRECTORY --holdout`.

```sh
resident SHADERS sweep22 poll 244444,27724,7744
resident SHADERS sweep22 poll 27724,7744,244444
resident SHADERS sweep22 poll 7744,244444,27724
```

Each digit denotes one pass width. Medians exclude setup and warmup.

| Path | Sweep GPU µs (20) | Holdout GPU µs (30) | Holdout host ms |
|---|---:|---:|---:|
| 27724 | 444.592 | 431.296 | 4.932 |
| 244444 | 450.656 | 437.376 | 4.978 |
| 7744 | 456.528 | 447.680 | 4.924 |

After rebuilding the shader, native and native-reverse returned the
selected five-pass path and verified dense outputs. Pooled medians over
20 timed trials were 431.296 µs GPU and 4.924 ms host. Matching sppark
NN runs measured 62.272 µs GPU and 6.903 ms host. Host paths differ in
transfer, synchronization and validation. The 1.4% GPU improvement over
the previous path in the holdout does not establish a host improvement.

### Workgroup address and phase specialization

A layer at depth d uses a frequency mask below bit d and a remaining
input mask above that cut. Fe CTFE shifts the second mask into global
slot coordinates and stores the union as one word per layer. Each
butterfly filters its low slot once. Setting the masked top bit recovers
the partner, since the low operand is in the first half. Both inputs
share the low frequency digit. The workgroup address calculation
interleaves the group and lane fields with disjoint ORs. The shader
wrapper checks the grid and cut bounds before entering the round loop.
Both twiddle loads, all fault checks on those loads and both barriers
remain in the workgroup program.

Use the previous commit cd9f80c340 as the control. Export compact_ntt
and cooperative_tile at both revisions. Run resident on the RTX 5090
with each directory and arguments `sweep22 poll 27724,7744,244444`
and `winner poll`, in new, old, old, new order. GPU medians in µs,
20 trials per cell after warmups, same placement prices throughout.

| Size and widths | Prior | Packed masks and split address |
|---|---:|---:|
| 4M 27724 | 431.632 | 382.688 |
| 4M 7744 | 446.960 | 399.104 |
| 4M 244444 (no workgroup pass) | 437.872 | 438.384 |
| 65K 277 | 23.536 | 23.312 |

A preliminary masks-only run of 27724 took 392.992 µs. No register
allocation or occupancy measurements were taken. The ABBA host medians
for 27724 were 4.935 and 4.991 ms respectively. A separate native and
native-reverse rerun returned 382.512 µs GPU and 5.028 ms host against
67.856 µs and 7.394 ms for sppark. CUDA timing varied between runs.
The prior sweep does not establish optimal placement for this new code.

The native workgroup_twiddle_law compares the addresses and both
exponents with the division-based phase at all 16-layer groups and
all legal workgroup starts for three shapes. At 22 layers it samples
endpoints, single bits and their complements. The Lean browser and
register certificates cover placement and the leading private region.
They do not prove this new workgroup arithmetic.

### Recalibrating placement after packing the masks

On the RTX 5090, repeat both sweep orders above with the packed kernels.
Rotate the first three paths in the order 72724,27724,7744 then
27724,7744,72724 then 7744,72724,27724. Use
`sweep22.py DIRECTORY --holdout --fe` to regenerate OBSERVED22.
Only the two training runs supply prices. All 92 training and nine
holdout executions checked the full dense output before timing.

| Widths | Training GPU µs | Holdout GPU µs | Holdout host ms |
| --- | ---: | ---: | ---: |
| 72724 | 389.632 | 376.016 | 5.138 |
| 27724 | 395.520 | 382.800 | 5.002 |
| 7744 | 408.480 | 399.024 | 5.122 |

Moving the first workgroup pass ahead of the first pair wins in all
three holdout positions, saving 1.77% on device. Host latency increased.
The arithmetic, pass count and set of widths stayed fixed.

Rebuilding from the new prices and running native-reverse and native
confirmed that Fe emitted 72724. Across 20 timed 4M transforms the
median was 376.368 µs GPU and 5.489 ms host. The corresponding sppark
CUDA NN runs measured 61.872 µs GPU and 7.025 ms host. The GPU gap is
6.08×. The host numbers include each harness's own transfer and
synchronization costs and cannot isolate kernel performance.

### Register pairs inside a seven-layer tile

At any internal boundary, producer lanes i and i+32 own four words.
Read the next layer's pullback in pairs. Each consumer requests a
word j and its partner j+64. Inverting the first request yields the
two consumers of the sums and differences for each i. The Fe CTFE
function `structure::exchange::register_pairs` checks the partner
relation, bounds and uniqueness before returning the assignment.
Changing logical lane numbers between layers lets one invocation
evaluate both consumers using four private values. A fixed partition
of lane numbers would miss this opportunity.

`register_tile_law` evaluates all 21 coverings of seven layers by
singletons and pairs on the 128-element ramp and compares each result
with the direct DFT. This is a native interpreter of the candidate
schedules. The current GPU entry still exchanges after every layer.
A GPU realization must preserve fault reporting and suppress publication
for the entire failed workgroup, even when one invocation owns several
butterflies. An observed intermediate layer also needs an explicit
publication or a break in the pair.

### Attributing the 4M gap

Run `resident SHADERS trace-native poll > trace.log`, then
`python3 trace_native.py SHADERS trace.log`. The script cross-checks the
private layer fields against the cooperative phase masks and checks the
timestamp sums against each timed run. It counts power-zero operands
in the active 72724 path assuming the normal root table. It does not
count instructions retired by hardware.

On the RTX 5090 the ten timed medians in µs were as follows.

| First layer | Width | Pass | Preceding gap |
| --- | ---: | ---: | ---: |
| 0 | 7 | 98.736 | 0 |
| 7 | 2 | 42.848 | 17.040 |
| 9 | 7 | 96.896 | 11.728 |
| 16 | 2 | 42.000 | 16.032 |
| 18 | 4 | 44.144 | 13.664 |

Median totals were 324.656 µs inside passes and 58.464 µs between
them over a 382.752 µs span. Medians need not add. The gaps include
parameter copies, dependencies and timestamp overhead. The separate
two-timestamp run measured 376.368 µs. These are native Vulkan runs.
No browser is involved.

Of 92,274,688 factors, 50,331,647 are unity. For each layer the low
and high fields are disjoint, their product is below N and either
zero field suffices. Count the union by inclusion-exclusion. Neither
private pair at layer 7 or 16 reaches the leading-pair specialization.
The hot tile loads two factors and performs two Montgomery products
per butterfly. A CTFE specialization can remove statically known
identities given a guaranteed root table. Arbitrary table contents,
bounds failures and observable intermediate outputs need separate
treatment. Lane-varying tests may diverge. This count is an opportunity
bound, not a prediction of speedup.

### Skipping multiplication by the field identity

The cooperative path compares the loaded word to the Montgomery
representation of one. The private fused path compares the reduced
factor. Both retain the load, including its bounds check. The
cooperative path takes the full product for noncanonical encodings
of one. The law test includes those encodings and several possible values for
the zero-exponent entry. These branches concern public NTT factors.
They would need a separate timing analysis for secret tables.

For consecutive blocks of 32 logical lanes, trace_native.py predicts
12,582,912 of 29,360,128 operands per seven-layer pass are identities
across the entire block. This is a model of the lane mapping. It
does not certify subgroup placement or actual executed instructions.

Repeat the native poll run on RTX 5090 in ABBA order with A at
569440e99a and B with both changes. Each invocation checks dense
outputs before timing. Pool the ten timed iterations per run by variant.

| Shape and widths | A GPU µs | B GPU µs | A host ms | B host ms |
| --- | ---: | ---: | ---: | ---: |
| 4M 72724 | 375.984 | 358.912 | 5.533 | 5.286 |
| 65K 772 | 27.360 | 27.376 | 0.196 | 0.275 |

GPU time fell 4.54% at 4M. The 65K timing was effectively flat.
The two 4M baseline host medians were 6.022 and 4.861 ms, so the
observed host difference is too small for a speedup claim.

For attribution, repeat with trace-native, first enabling only
scaled_word in cached_region, then also scale_private in fused.
The two workgroup passes went from about 98 and 97 µs to 92 and
95 µs. Adding the private change reduced the last four-layer pass
from 44.1 to 39.2 µs. These runs include extra timestamp queries.

### Terminal specialization

Fe CTFE checks the last four layer descriptions for a single low
frequency bit and all remaining input bits. When a 16-register pass
ends at the transform boundary, the local digit already occupies the
high four bits. The same fused definition can therefore use i+k*stride
at every step and replace the general phase by a one-bit mask times
the remaining high input. Other placements retain the generic path.

The terminal_cut_law checks the phase and both address formulas for
every local digit and step, using prefix endpoints, single bits and
complements. With trace-native on the RTX 5090, the final 4M pass in
ABBA order took 39.216, 32.064, 32.048 and 39.216 µs. The measured
totals were 365.248, 360.848, 356.464 and 366.496 µs. All four runs
verified the full dense result. The earlier placement calibration
predates this specialization.

### Browser buffer lifetime

The generated GPUBuffer.destroy binding in src/buffer_bridge.fe emits
a reverse walk over the successfully allocated prefix of a profile.
The adapter calls release_buffers on every exit, checks the entire
slot sequence, then destroys those handles. Device teardown remains
the fallback if the Wasm call traps. Run checkRelease(html) from
check-preview.js alongside checkDevice and checkRefusal. It covers
three buffers allocated before failure, six on readback failure and
48 across the seven successful profiles and the product.

### Generated DOM responses

The explorer_respond export interprets the pure graph routing decision.
Fe generates addEventListener, preventDefault and focus from reduced
WebIDL. A response can request cancellation [1], rendering [2, event]
and focus [3, handle, preventScroll], in that order. An invalid submit
only cancels. Modified navigation keys produce no operations. Layer
navigation keeps scroll position and register inspection permits scrolling.
The adapter snapshots the response before rendering reuses the Wasm log.
Focus handles resolve against the freshly rendered article.

launch-certificate.mjs compares the generated response to explorer_route
for 5,208 combinations of handler, button, key and index. checkPreview
exercises actual keyboard and pointer interactions in Chromium, including
invalid submissions and modified navigation. Lean checks the schedule
receipt separately. The DOM selector table, browser event decoding and
actual calls remain in the preview adapter.

### Deriving the butterfly owners inside a cooperative pass

For seven layers the Fe constant `EXCHANGE` contains seven partner
masks and eight maps from physical pair number to logical butterfly.
Each map includes the local pair bit and five lane bits. Fe inverts
the current layout, checks that each pair is intact and certifies
all 64 images before retaining six basis columns. Each layer can now
compute its own logical index directly, without waiting on an index
from the preceding layer. The final map drives scatter.

The native diagnostic still uses a JS wrapper to emit WGSL. In
`basis` mode it checks the Fe columns against independent bit insertion
for 896 ordered reads and rejects a deliberate swap at the last
boundary. The wrapper groups bits with equal displacement into masked
shifts. Both variants require 32 participating lanes per subgroup.
The Fe arithmetic, phase function and remaining passes stay fixed.

With WASM built from this ingot, SRC containing the original mixed22
shaders including placed-4-0.wgsl and placed-4-9.wgsl, and RUNNER the
resident executable built with route_probe and spv_probe, run from
this directory with an empty absolute output directory OUT.

```sh
set -eu
node route_probe.mjs "$WASM" "$SRC" "$OUT/recurrence8" direct8 unroll
node route_probe.mjs "$WASM" "$SRC" "$OUT/basis8" direct8 basis
i=0
for mode in recurrence8 basis8 basis8 recurrence8; do
    i=$((i+1))
    base="$OUT/ownership-$i-$mode"
    gpu-run --timeout 100 "$RUNNER" "$OUT/$mode" native poll placed-auto fe >"$base.log" 2>"$base.err"
done
python3 route_report.py "$OUT" ownership
```

One RTX 5090 run with cuts [7, 2, 7, 2, 4] and product mask 5
gave the following medians over ten timed transforms per block.

| Logical index | GPU first block µs | GPU second block µs | GPU pooled µs | Upload through mapped readback ms |
| --- | ---: | ---: | ---: | ---: |
| Recurrence | 207.680 | 207.712 | 207.680 | 12.567 |
| Fe layout columns | 205.392 | 205.248 | 205.360 | 12.548 |

Each block checked all 4,194,304 outputs of a dense geometric input
before timing. GPU timestamps cover the whole five-dispatch transform.
Host timing excludes input construction, pipeline creation and result
verification. The difference is small and specific to this device
and schedule. This experiment does not select a new browser default.

### Replaying the 4M schedule after literal sharing

The small F17 case in ../nested/PREFIX.md changed dramatically with
literal sharing and early initialization. To check the effect on the
larger application, repeat the basis8 export above with the new
shapes_matrix shaders as SRC, targeting hoist-basis8 with the same
Wasm planner. Use the same route_probe and spv_probe runner.

```sh
set -eu
i=0
for mode in basis8 hoist-basis8 hoist-basis8 basis8; do
    i=$((i+1))
    base="$OUT/late-$i-$mode"
    gpu-run --timeout 100 "$RUNNER" "$OUT/$mode" native poll placed-auto fe >"$base.log" 2>"$base.err"
done
python3 route_report.py "$OUT" late
```

The original basis8 export predates intervening Fe client changes.
This comparison checks the resulting application across revisions.
All six validated SPIR-V module fingerprints agreed in all four runs.
Both schedules checked every output before timing. The RTX 5090
five-dispatch medians over two blocks of ten timed transforms were
205.600 µs before and 205.680 µs after, with 12.698 and 12.724 ms
respectively from upload through mapped readback. There is no evidence
of a speedup for the large transform.

### One or two workgroup pages

Each exchange has producer writes, a publication barrier and consumer
reads. With one page, another barrier separates those reads from the
next writes. With two pages a lane can write its next result immediately
after its own gather. Other lanes still reading the previous result use
the other page. The next publication barrier protects page reuse two
rounds later. For seven specialized rounds this changes 13 barriers to
seven, at the cost of doubling scratch and per-tile failure storage.

The pure lane function, operand order, dispatch cover and external ABI
are identical. An inactive tile must stay inactive on all later rounds,
even when the next page's failure flag is zero. At most one page has a
nonzero code. Every invocation crosses every barrier. Lane zero combines
the two flags only after the final barrier. The existing convention for
simultaneous faults within a phase remains in force. The argument leaves
the winner unspecified when distinct codes race in one phase.

Run the native tests in ingots/parallel_plan and Lean on ExchangeOrder.lean.
The proofs model cross-lane epochs and first failure assuming a common
per-tile observation at each barrier. They do not verify the WGSL compiler.
The compact Fe Wasm exports expose each scheduling choice. The checker
compares the four physical shaders with these witnesses, checks page
reuse independently and rejects mutations of barriers and page offsets.

Build this ingot to Wasm and set WASM to shapes_const_compact.wasm.
Set DIR to the complete shapes_matrix export, RUNNER to the spv_probe
build of resident.rs and LOGS to an empty directory. These two policies
force a storage choice for measurement. They use the same Fe product
mask, 4-tile placement and unrolled rounds, with the ordinary workgroup
transport. Subgroup diagnostics use different generated code.

```sh
set -eu
node check-pages.mjs "$WASM" "$DIR"
i=0
for mode in fe-one-page fe-two-pages fe-two-pages fe-one-page; do
    i=$((i+1))
    base="$LOGS/pages-$i-$mode"
    gpu-run --timeout 100 "$RUNNER" "$DIR" native poll placed-auto "$mode" >"$base.log" 2>"$base.err"
done
python3 route_report.py "$LOGS" pages
```

On RTX 5090 the one-page blocks took 209.824 and 209.760 µs, and
two pages took 213.344 and 213.584 µs. Pooled medians were 209.824
and 213.408 µs for the whole five-dispatch GPU interval. Upload through
mapped readback medians were 12.629 and 11.609 ms. Host time varies
substantially between calls. Both runs verified 4,194,304 dense outputs
each block. Only the two cooperative SPIR-V modules changed. Fewer
barriers did not outweigh the other changes in this measurement.
Keep one page as the default. The extra storage, addressing and sticky
failure test all change together. No single cause follows from this test.

### Retaining every legal implementation for calibration

Use `parallel_plan::frontier::covers` when the measured cost belongs to
a whole sequence. Supply the widths of interchangeable implementations,
mandatory cuts after layers and availability by starting layer. Distinct
IDs of equal width survive. A parent can price the resulting witnesses
without assuming independent timings. Use the path solver instead for
layout dependencies across cuts.

The search visits candidates from the final pass backwards. For six
implementations and four passes the unpruned tree contains at most
6 + 36 + 216 + 1296 = 1554 candidate edges. A time or storage budget
that cannot enumerate the whole menu yields zero rows and an incomplete
flag. A complete empty menu instead means no legal schedule exists.
This bound counts candidate edges, not evaluator instructions.

In the snapshot experiment, the reader at layer one requires a cut.
The other three launches admit 36 physical plans. Reproduce the check
against independently enumerated Lean data from this directory.

```sh
node check-layouts.mjs "$out" json frontier > "$out/frontier.json"
node frontier-certificate.mjs "$out/frontier.json" > "$out/Snapshot.lean"
lean "$out/Snapshot.lean"
node check-layouts.mjs "$out" verify calibrated
```

The closed theorem checks starts, widths, tile counts, group counts,
publication and order for the supplied menu. It makes no claim about the
Fe compiler, GPU arithmetic or optimality on other devices. The nested
scan uses the same search with three blocks, four possible widths, a cut
after eight values and a bound of 4 + 16 + 64 attempts. Its six recipes
all agree with the bush scan on noncommuting affine maps.

### Shared listener lifetime

The explorer uses `web_events` with Orbit. Regenerate the explorer Wasm
before packaging. Its method table now includes removeEventListener.
The five graph registrations share one lifetime. Failed installation
unwinds already installed callbacks, and failure or a non-persisted
page exit closes the group. A persisted page keeps its callbacks for
history restoration. Use checkPreview and tracePreview to replay the
graph controls and compare the actual schedule after rebuilding.

### Pricing cooperative groups

The four-tile layout interleaves four groups and eight lanes of each tile
in 32 consecutive invocations. At each join, project those five varying
bits with the same tile_slot used to place data. When a phase digit
intersects that projection, some invocation in every group can make the
digit nonzero. Otherwise its original nonzero count applies. The two
digits have disjoint bits, so these choices can hold simultaneously.
Multiply the counts and divide by 32. This models an active group for
each half of a butterfly. Actual hardware issue width is an assumption.

The price now depends on the placement at the cut. The scalar Cartesian
argument no longer suffices. Fe shares the legal cover menu with the
scalar policy, bounds each cover by shrinking every join to its two
adjacent leaves, then applies interval search to the surviving covers.
The two endpoint factors are tabulated separately to stay within the
default CTFE budget. The native group_optima test solves all nine covers
without pruning. Association.lean checks both optima over every legal
tree and cover, including the case where a reader needs layer zero.

Export association_blocks, cooperative_tile and compact_ntt to the
same FE_GPU_OUT_DIR. In Chromium with WebGPU timestamps, supply the
WGSL files keyed by stem to validateActive(shaders, visible, control,
reverse). Run both orders for each reader setting. The control string
is 277 for private and 1717 for visible. Save JSON as
joint-active-{private,publish}{f,r}.json alongside the joint calibration
logs. Run python3 active_report.py LOGS FE_GPU_OUT_DIR to refit, solve
without pruning, compare exact shader masks, enumerate group activity
and report paired deltas. Run lean Association.lean separately.

On one Slab Chromium AMD RDNA 3 session, private GPU medians were
236.6 and 236.2 µs, compared with 250.5 and 250.8 for scalar pricing
and 239.6 and 239.9 for bush. With a reader the active policy took
254.5 and 255.0 µs, effectively tied with bush. These are sums of
timestamped passes. The separate span includes inter-pass gaps and the
wall timer runs through output mapping. Compilation and setup are
separate. There was no consistent wall-time win.

## Same-device radix-four control

Run the full shapes_matrix integration suite with FE_GPU_OUT_DIR
set to an absolute directory. Evaluate the DevTools function emitted by
`node time-radix4.mjs "$FE_GPU_OUT_DIR" forward` in a WebGPU browser with
timestamp queries. Repeat with reverse. Save the returned JSON objects and
run `python3 radix4_report.py "$FE_GPU_OUT_DIR" forward.json reverse.json`.
The timing control lives outside the deployed demo.

All five programs run the forward 65,536-point BabyBear transform on
natural-order input and return natural-order canonical residues. They
share the verified Montgomery root table format, command submission,
per-pass guard and status checks, and full BigInt reference. The three
inputs exercise arbitrary words, an impulse and values at field boundaries.
Each run rotates the order for one warmup and 36 measured rounds.

The handwritten WGSL factors the transform as 256 by 256. Each pass
computes 256 independent transforms of length 256. The first transforms columns
and multiplies by the cross factors before transposing. The second
transforms the remaining coordinate. Each workgroup processes four
columns with four coefficients per invocation and three barriers across
alternating scratch arrays. The two additional controls insert the emitted
Fe arithmetic unchanged into that schedule. One passes canonical operands
directly to mul. The other calls scaled_word, including its reduction and
identity test. These are diagnostic hybrids.

| RDNA 3 WebGPU | GPU sum µs F/R | GPU span µs F/R | Wall ms F/R |
|---|---|---|---|
| Generated active | 246.90 / 247.75 | 284.05 / 285.12 | 3.70 / 3.50 |
| Generated bush | 243.60 / 243.28 | 280.69 / 280.77 | 3.70 / 3.65 |
| Handwritten | 82.31 / 80.89 | 100.95 / 99.71 | 3.70 / 3.50 |
| Hand schedule + Fe mul | 83.00 / 84.26 | 101.57 / 102.89 | 3.70 / 3.60 |
| Hand schedule + Fe scaled_word | 106.64 / 105.62 | 125.09 / 124.23 | 3.70 / 3.60 |

F/R denotes forward and reversed benchmark order. Wall time includes
upload and readback through map completion, excluding compilation, root
setup and CPU verification. The direct multiply costs little on this
schedule. The scaling helper costs about 30% here. Neither measurement
isolates its cost in the generated 2+7+7 plan. The remaining differences
include root loads, checked indexing, synchronization, addressing,
dispatch count and register use. No production CUDA comparison follows.

## Generated register exchange

The two-pass kernel now runs from Fe. Each invocation owns one
`Comp<Pair, Pair>`. Its two pair transforms, one nontrivial twiddle and
two more pair transforms preserve natural order. The native quartet_law
compares the specialization with the ordinary shape transform. A 256-point
factor uses four of these stages. The first pass multiplies its output
by the cross twist and transposes. The second returns the natural spectrum.

The square decomposition and four-value register factor are explicit
choices for this candidate. Fe CTFE derives the round count and selects
one, two or four tiles using the complete forward measurements for this
device, the scratch budget and the workgroup limit. An intermediate reader
rules out the entire private plan, including at the transposed boundary.
The family emits the selected geometry and register map together.
The integration test reads the geometry through GIR before lowering
the map. The timing harness can also force each physical width.

RegisterGrid checks dimensions, storage, arity and permissions.
The lane can read only binding 2. The wrapper owns input, output,
alternating scratch and a sticky failure word for each tile. It inserts
the output digit above the completed low digits between rounds. Three
exchange barriers separate the data pages. A fourth barrier ensures that
a lane fault in the last round withholds the whole tile. As with other
exchange entries, the host supplies disjoint input and output, initializes
status to zero and discards all results on nonzero status.

Run the full shapes_matrix suite with FE_GPU_OUT_DIR as above, then
`lean RegisterGrid.lean` and `python3 register_replay.py "$FE_GPU_OUT_DIR"`.
The proofs cover the root exponents and the inverse scratch map.
The replay reads emitted addresses, propagates formal DFT coefficients
and checks five deliberate mutations per width. It assumes the local
DFT and checks its routing. Numerical verification separately checks
the generated arithmetic. Compare register_round.wgsl with register_4.wgsl
for this profile. Add `sweep` after the order argument of time-radix4.mjs
and after the two JSON paths of radix4_report.py to include all widths.

Fresh AMD RDNA 3 runs on the generated family, in microseconds unless
marked otherwise. Each order rotates eight programs over 36 timed rounds
and one warmup. Both use the same three inputs and guard checks.

| Transform | GPU sum F/R | GPU span F/R | Wall ms F/R |
|---|---:|---:|---:|
| Previous active | 244.52 / 247.14 | 280.21 / 284.33 | 2.80 / 3.65 |
| One tile | 189.94 / 193.91 | 206.69 / 212.56 | 2.80 / 3.50 |
| Two tiles | 153.49 / 154.47 | 170.34 / 172.50 | 2.75 / 3.50 |
| Selected four tiles | 127.98 / 132.69 | 144.47 / 151.22 | 2.80 / 3.50 |
| Handwritten | 74.00 / 79.61 | 90.45 / 98.45 | 2.80 / 3.40 |

Paired GPU ratios to the handwritten control were 1.736 and 1.666.
The wall measurements show no consistent improvement. This is a private
forward transform at one size on one device. The benchmark uses the
same test host for every program.

### Inspect the two-pass transform

Select Square split (8 + 8) in the explorer. Each pass covers eight
binary layers. Pick a butterfly to see its workgroup, lane and quartet,
including the alternating scratch pages. The first pass applies the
cross-factor weight on output. Layer nine reads the weighted value.
The private plan cannot supply an intermediate snapshot. Select an
exposed profile to request one.

The generated browser host runs all ten profiles. The square plan
uses a fixed 8 + 8 split and chooses tile count using the recorded
calibration in register-profile.json. Packaging checks the winning
geometry and all three measured shader bodies up to temporary names.
These prices describe the calibration device, not a fresh browser timing.

Capture tracePreview from check-preview.js and pass the resulting JSON
and built Wasm to the independent replay and Lean certificate generator.

    node check-launch.mjs shapes_const_compact.wasm trace.json --exhaustive
    node launch-certificate.mjs shapes_const_compact.wasm trace.json > Replay.lean

Exhaustive replay compares 19 fields per butterfly across 5,242,880
nodes. The certificate checks launch structure. Device output checks
and deliberate shader mutations separately exercise numerical results.

### Choosing the matrix shape

At 65,536 points the private quartet program admits three ordered
factorizations within 256 threads and 16 KiB per group. The local digit
has two bits. Each factor needs at least two digits, at most ten bits
and a whole number of digits. Together the factors must cover 16 bits.
The 64, 256 and 1,024 point axes use 16, 4 and 1 tiles respectively
at full occupancy. Each axis therefore launches 64 workgroups.

For rows R and columns C, input i·C+j contributes to output v·R+u
with exponent C·i·u + j·u + R·j·v modulo R·C. The first axis stores
at j·R+u with the middle term already applied. The second reads that
array by column and writes v·R+u. Swapping factors changes which
axis pays for the twist. Prices are for the complete ordered pair.

On AMD RDNA 3 with WebGPU timestamps, each cell gives forward and
reverse program order. The transform direction stays forward. Each
run rotates eight variants through 36 timed rounds after warmup.

| Split | GPU sum µs | GPU span µs | Wall ms |
|---|---:|---:|---:|
| 6 + 10 | 137.40 / 135.72 | 158.18 / 157.26 | 3.20 / 2.90 |
| 8 + 8 | 131.27 / 129.30 | 162.08 / 158.68 | 3.30 / 2.90 |
| 10 + 6 | 119.75 / 115.84 | 148.46 / 145.93 | 3.30 / 2.90 |
| Handwritten WGSL | 76.80 / 74.52 | 99.27 / 94.00 | 3.30 / 2.90 |

Fe uses the forward sum medians rounded to ns. The reverse order
confirms the ranking. The time from submission through readback shows
no clear advantage. The external comparison runs the six specialized
shaders. The explorer also retains its shared square shader.

Run shapes_matrix with FE_GPU_OUT_DIR set, then in this directory run

    lean RegisterGrid.lean
    python3 register_replay.py "$FE_GPU_OUT_DIR"
    node time-radix4.mjs "$FE_GPU_OUT_DIR" forward axes
    node time-radix4.mjs "$FE_GPU_OUT_DIR" reverse axes

Evaluate each printed function on the same WebGPU device and save its
returned object as JSON. Check both captures with

    python3 radix4_report.py "$FE_GPU_OUT_DIR" forward.json reverse.json axes

The GPU test also checks the exact intermediate for a dense geometric
input. At frequency u put q = 31·ω^u. A column j sums to
q^j·(1−31^65536)/(1−q^C). Multiplying through by the denominator
checks every word without a second butterfly implementation. The
final spectrum uses the same identity with C = 1. A wrong pass tag
must fault before any output becomes visible.

For the recorded calibration pair only, append `calibration` after
`axes` in the Python command. This additionally checks that the
device family and forward medians match the Fe price table. Use the
ordinary command for independent repeat measurements.

### Inspect the selected pair

Measured factor split opens on the private 10 + 6 plan. At layer ten
the last register round writes the transposed and weighted intermediate.
Follow an output to layer eleven. The next shader reads a column of the
same buffer with a different lane assignment. The footer reports the
physical workgroup and invocation. The four-port table shows the actual
buffer or alternating workgroup page offsets in words.

Fe chooses the ordered pair at compile time. The receipt encodes both
depths, tile counts and digit width. The browser uses the generated plan
for the pipeline slot, pass boundaries, group counts and publication.
Packaging checks the receipt, price table and six calibrated shader
bodies against axis-profile.json before including only the winning pair.
The page reports recorded AMD RDNA 3 prices. It verifies results locally
on three inputs without recalibrating the user's device.

The launch certificate checks the captured calls against the display
and the selected split against the three recorded medians. Its
completeness claim covers two private passes of whole two-bit digits
under the ten-bit axis bound. Tile counts are fixed per split. A
first-layer reader still requires a different profile.

### A layer-one reader inside the first register digit

The observable result is the spectrum together with the first layer
in natural order. A late reader accepts a saved copy. An early reader
must see that layer before the next one executes. Only the former
admits fusion through the first layer. The four-pass plan retains the
boundary required for the latter. No early-reader latency was measured.

The Fe generator binds the even and odd child transforms once using
`bind_local`. Both result forms share the two joins. The observed
form also returns each child's sum and difference in the upper half
of its result. The first round keeps those four words until the tile's
last fault check. The wrapper owns a separate output at binding 3.
For column c, lane l, lane count L and column count C, pair j starts
at input (l+jL)C+c. Its other input is 32,768 positions away. Store
the sum and difference at twice the first position and its successor.

The host supplies disjoint resources, including 65,536 extra words for
the saved layer, and discards both outputs on any fault. A faulting
tile stores neither. A different tile may already have written its
own values. The plan withholds the fused offer if the buffer is short,
if the observer is early, or if another intermediate is required.
In the browser experiment each snapshot travels to staging before the
second pass. One map at the end reads both results.

Run the full shapes_matrix suite, RegisterGrid.lean and register_replay.py
as above. The device test checks the intermediate against the private
program and the saved layer against direct modular arithmetic. Replay
reconstructs every snapshot owner from the emitted WGSL. Generate the
two external browser functions, run them on one device and save the
returned objects.

    node time-prefix.mjs "$FE_GPU_OUT_DIR" forward
    node time-prefix.mjs "$FE_GPU_OUT_DIR" reverse
    python3 prefix_report.py "$FE_GPU_OUT_DIR" forward.json reverse.json

Append `calibration` to the report command for the recorded pair. This
also compares forward medians with PREFIX_NS. Each order rotates four
programs over one warmup and 36 timed runs on three inputs. Each run
checks all 65,536 words of both outputs and the guards. All four paths
receive the same extra buffer initialization in the timing fixture.

| Layers | GPU sum µs F/R | GPU span µs F/R | Wall ms F/R |
|---|---:|---:|---:|
| 1 + 7 + 1 + 7 | 269.71 / 270.05 | 354.89 / 356.65 | 4.05 / 4.30 |
| 6 + 10 | 143.41 / 143.39 | 188.65 / 189.80 | 4.10 / 4.05 |
| 8 + 8 | 137.82 / 138.26 | 183.28 / 184.87 | 4.20 / 3.95 |
| 10 + 6 | 138.66 / 138.86 | 183.45 / 185.01 | 3.95 / 4.20 |

Fe chooses 8 + 8 on this AMD RDNA 3 calibration. The paired GPU
speedup over the four-pass control is 1.95 in both orders. The
difference from 10 + 6 is under a microsecond, with no consistent
end-to-end win. This is an external resident benchmark. The explorer
uses a different acknowledgement protocol and makes no wall-time claim.

Select **Measured split + snapshot** in the explorer. The Fe host
allocates a seventh buffer and reserves an extra staging word for its
guard. The first dispatch computes eight layers. It writes layer one
to the separate buffer and layer eight to the next pass's input. The
host checks both guards and compares all 65,536 saved words against
the direct butterfly before it permits the second dispatch. Select
**Inspect layer 1** to see both saved addresses for the current index.

Packaging binds the three ordered pairs and the four-pass alternative
to prefix-profile.json. The rows contain the forward samples above,
without warmup, and SHA-256 hashes after renaming generated temporaries
in first-use order. Cut zero labels the four-pass control. Lean checks
the selected price against all four medians. The other exposed profiles
retain a dispatch boundary after layer one.

### Time the acknowledged snapshot profiles

Load time-ack-prefix.js in a browser on the explorer origin. Save the
results of these two calls as forward.json and reverse.json. Save the
independent tracePreview result from check-preview.js as trace.json.

    await timeAckPrefix('/explorer.html', false)
    await timeAckPrefix('/explorer.html', true)
    python3 ack_prefix_report.py index.html trace.json forward.json reverse.json

The disposable frame runs all ten profiles first, then reuses the
compiled pipelines for isolated serial pairs. Each job allocates fresh
buffers, sets up its schedule, transforms the same three inputs, checks
three snapshots and three spectra and releases its buffers. A pair runs
in alternating order. Discard round zero. All 48 timed pairs on Slab
AMD RDNA 3 with explorer 206671d120 favored the saved layer.

| Median per three inputs | Boundary F/R | Saved F/R |
|---|---:|---:|
| Wall ms | 53.65 / 56.70 | 38.95 / 36.70 |
| Submit through map ms | 39.20 / 40.65 | 22.55 / 22.50 |
| Copy and verify ms | 9.05 / 9.55 | 9.40 / 8.85 |
| Input preparation ms | 2.80 / 2.85 | 3.05 / 2.85 |

Median paired wall speedups were 1.47× and 1.57×. The saved route
needs seven submissions including setup. The boundary route needs
thirteen. Submit through map includes GPU work, copies and host waits.
These intervals cannot isolate the cost of WebGPU. The wall interval
excludes page load, compilation, other profiles and rendering.

### Ask for the first layer

In the butterfly explorer, pick a reader deadline or take away one word of spare space. Each request moves to layer 1 at the current butterfly. The page initially verifies the measured factor split and the polynomial product. Selecting a new profile runs it on demand. Returning to a verified profile reuses the checked result until reload. Fe selects a precomputed plan using the same publication rule as the affine scan. The adapter checks both the command and schedule word before showing the result. Changing the execution dropdown clears the request.

The retained profile uses 65,536 extra words and two passes of eight layers each. The early reader and the 65,535-word budget both select a boundary after one layer, then seven, one and seven. The price comparison uses the saved AMD measurements. To replay, run checkPreview and tracePreview from check-preview.js on the exported HTML in a secure WebGPU context. Pass the Wasm path and the trace JSON path to launch-certificate.mjs. Check its output with Lean after compiling Readers.lean and Association.lean from the same checkout.


The selected_batch entry checks the budget and projects the pipeline mask from the launch plan. selected_groups emits the corresponding bind groups. Every request drains its device before another starts. Rapid changes supersede queued requests. The diagnostic full batch remains available to checkPreview and tracePreview. Run checkDemand and checkDemandFailure from check-preview.js on the exported HTML to check the shipped single-profile path. These inspect actual browser calls, repeat selections, a stale reply, invalid bindings, a short budget and a superseded compilation. Use timeBundles with two downloaded exports to compare time to the verified graph and product. Its optional per-input mode assumes a full batch.

### Immutable requests across a device lifetime

The reusable Fe actor in ingots/webgpu_queue/src/menu.fe owns the requested key, the one active ticket and the set of verified keys. A key stands for fixed inputs and a fixed implementation for this page load. Never use this cache for changing input data without changing the key. Once the host has checked every output and released the device, a successful receipt permits the graph to be reconstructed from the command and schedule alone. No GPU data or per-profile Wasm instance needs to be cached.

For an A, B, A selection while A runs, A can serve the last request. For A, B, C only C may follow A. A stale ticket cannot discharge a new run, even with the same command. A late failure of A leaves an already verified view of B intact. The browser transports the actor state, schedules requested microtasks and passes completion messages back. The host is trusted to report device results and preserve that state.

Run node check-menu.mjs WASM TRACE with the current tracePreview JSON. It compares 500 sequences of 100 messages against an independent set and single active job, then reports total checks including invalid messages. Run checkMenu on the exported HTML for two real compilation interleavings. checkDemandFailure checks a delayed failure, a wrong word and insufficient storage.
