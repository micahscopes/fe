# Orbit

The live explorer uses one interface. Export with `node demos/orbit/perturb/deep.mjs "$out" "$out/home.png" > "$out/index.html"` after building the two Wasm ingots and the preview kernel as below. Install deep-redirect.html as deep.html for old bookmarks. Overview changes the camera in place. Browser Back restores a completed camera. A v2 address stores the ten Q96 renderer words. Valid old v1 addresses restore the centre and horizontal span within the new camera limits. The new minimum half-span is 2⁻⁶².

The Fe input reducer returns a delay for expensive sampling. Motion updates the retained image immediately. A release with no remaining contacts schedules the render without a delay. A pause during contact or a wheel burst schedules it after 120 or 70 ms respectively. A projected image covering the square can skip both preview passes. CTFE generates the phase order for exact sampling. Splitting only the initial phase into four disjoint children shortens the first batch without changing any sample coordinates. Run `checkPinch("/",390,844,3)` from check-pinch.js on the served origin to replay a dense phone viewport. This uses synthetic contacts on the available GPU.

## Earlier discrete camera and isolated shader checks

Build both Wasm ingots with the same Fe compiler and use the matching GPU kernels. From the repository root, with an output directory in $out and the selected compiler in $fe, run

```sh
"$fe" build --backend wasm -O 2 --emit wasm --out-dir "$out" demos/orbit/fe/orbit_camera
"$fe" build --backend wasm -O 2 --emit wasm --out-dir "$out" demos/orbit/fe/perturb_reference
```

Generate the shaders with `FE_GPU_OUT_DIR="$out" cargo test -p fe-gpu --test orbit_preview --test perturb_probe` using an absolute output path and a Vulkan adapter. The page consumes orbit_pixels.wgsl, orbit_horizontal.wgsl, orbit_vertical.wgsl and orbit_fade.wgsl. Run `node demos/orbit/perturb/export.mjs "$out" page > "$out/orbit.html"`. Omitting the page argument emits the independent interval check for a WebGPU browser.

The camera exports allocate nonzero 64-bit epochs, reject late replies and pace the next band. The browser retains the epoch as a BigInt. A submitted promise retains its epoch and first row. An accepted readback advances the band cursor. Only a completely assembled layer may replace the canvas. The GPU work cannot be withdrawn once submitted.

The browser writes the exact view to the fragment after the current final frame
is painted. The `orbit=v1.…` value stores each renderer word as eight lowercase
hex digits, so sharing or reloading the address preserves deep coordinates.
Back and Forward replay the address without creating entries. Wheel edits
less than 200 ms apart share one history entry, and Reset is a discrete view
change. A failed or superseded frame leaves the address at the last accepted view.

Run `node demos/orbit/perturb/check-history.mjs "$out"` to replay history with
the built camera module and controlled render completions.

The frame producer caps each dispatch at 143,360 pixels. The first band uses the full capacity. Subsequent requests target 150 ms per band, including host work. Fe scales the previous row count by at most a factor of two in either direction. A floor of one eighth of capacity bounds the number of dispatches even when the reference alone is expensive. A shortened final band may be smaller. A different partition can change reference orbits and retries. Pixel coordinates and certified escape counts must stay invariant.

In a secure desktop WebGPU context, evaluate check-epochs.js and call `await checkEpochs(html)` with the exported page text. This disposable iframe renders at 1792 × 1280, zooms and resets while a readback is pending. It checks the reset image digest and displayed generations. The timings include host work. The probe interrupts the band containing row 520. It measures reset to map completion, next render start and first replacement canvas write separately. The last measure excludes browser compositing. Pass true as the second argument to interrupt the fade instead.

For a fixed-area comparison, run `node demos/orbit/perturb/time-packet.mjs "$out/perturb_reference.wasm" "$out/orbit_pixels.wgsl" --bands > probe.js`. Evaluate the emitted function in a WebGPU browser with timestamp queries. Each sample processes 40 rows in pieces of 40, 20, 10 or 5 rows. Compare maxWall for interruption cost and wall for total time. The latter includes the extra timestamp read. All partitions must match the unsplit counts and colours. The two test areas have different escape rates.


The overview keeps the displayed image in a moving plane. On release the exact gesture remains applied until the next complete layer arrives. The requested camera uses a discrete zoom grid. GPU bands never become visible individually. The browser compositor fades the retained canvas over the replacement and skips animation for reduced motion. The older shader blend is still available for isolated tests.

With motion enabled, `await checkEpochs(html,true)` resets during the first crossfade of a zoom. Both variants check for stale full-size writes and retained layers after the reset.

## Packet layout

The Fe declaration in ../fe/perturb_reference/src/packet.fe defines the payload. RecordWalk generates the word count, the sequential Wasm writer and the indexed GPU reader in field order. Each field supplies its own width. The signed real representation is the leaf conversion. Geometry is the header prefix. An edge carries its incoming local defect, distinct from the accumulated enclosure radius.

The browser asks the Wasm producer for prefix lengths. To compare with an earlier module, run `node demos/orbit/perturb/check-packet.mjs CURRENT.wasm PREVIOUS.wasm`. This exercises the previous byte contract, including deliberately asymmetric limbs and truncated extents. The grouped Fe tests check the derived reader against independently specified words. The Rust perturb_probe prepares generated declarations before diagnostics and checks whole, empty and partial edges in the GPU interpreter.

### Comparing packet readers

Run `node demos/orbit/perturb/time-packet.mjs CURRENT.wasm OLD.wgsl NEW.wgsl > probe.js` with the reference Wasm and two orbit_pixels shaders. Evaluate the emitted async function in a WebGPU browser with timestamp queries and call it once. It opens a device per shader, holds the producer and requests fixed and alternates execution order. Each view has two warm-up pairs and twelve measured pairs. Counts, colours, prefix and retries must match throughout.

The result includes input hashes and milliseconds. Compare the medians of `gpu` (compute pass) and `wall` (frame including packet production and readback) separately for each view and reader. Output comparison runs outside both timers. Device and pipeline setup is recorded separately and depends on cache state. Run the independent frame oracle too, since two readers can agree on an incorrect result.

### Frame delivery

Keep perturb_reference.manifest.json beside the Wasm file. The packager
uses the same WordSink binding as the transform explorer. The derived
writer fills a packet privately and sends it once. The host obtains the
header, edge stride and upper bound from Fe before requesting the packet.
Early termination may shorten the orbit by whole edges. The copied
prefix stays valid across asynchronous GPU work. The smaller camera
messages still use the scalar log.

## Readback ownership

Preview and band reads use the same Fe queue protocol as the NTT explorer.
Fe checks the full 64-bit frame epoch and decides whether a mapping must
be released. JavaScript pairs tickets with browser buffers, awaits promises,
copies current pixels, replays release actions and destroys the buffers.

Run `node check-lifetime.mjs <artifact-directory>` here with the Wasm and
manifest from perturb_reference. The controllable host exercises partial
allocation, failed compilation, submission and mapping, stale replies and
two reads finishing in reverse order. In time-packet.mjs the timestamp
read follows pixel readback. Wall time includes both waits.

## Compute passes

The Fe export `orbit_dispatch` maps a pixel operation to a sequence of
passes. The blur borrows the same temporary as the horizontal output and
vertical input. Both axes share the frame validity, geometry and fault
buffer. Fe encodes each pass with the same WebIDL-generated operations
as the NTT explorer. The host supplies the arena and replays the commands.

Run `node check-dispatch.mjs <artifact-directory>` to compare the emitted
routes, binding access and dispatch counts against the four WGSL files.
The extra workgroup exercises the shaders' bounds checks. Empty or
oversized launches and unknown operations must emit no commands.

Run `node check-pacing.mjs <path-to-orbit_camera.wasm> 150000 8` here to check the shipped row controller across timer boundaries. Its target applies to subsequent bands. The first full band and coarse preview can exceed it.

### Animation clock

Keep orbit_camera.manifest.json next to orbit_camera.wasm. Build the page
as above. The camera ingot uses the checked-in Window projection documented
in ../../webidl-catalog/README.md. It decides when to request, cancel or
retry a callback. The adapter retains the handle, delivers whole milliseconds
and releases a pending waiter when a newer view supersedes it.

Run `node check-animation.mjs DIR` here against the built camera. The
controlled provider exercises a zero handle, handle reuse, full-width
epochs, delayed and duplicate replies, rejection and invalid clocks.

### Discrete gestures

The camera exports a listener plan and a reducer for the deep-zoom grid.
A tap focuses the initial cell. A drag of at least five CSS pixels moves
the anchor from the starting cell to the release cell. Two contacts
move the midpoint and select the nearest power-of-two scale by comparing
squared distances. Wheel events move one level around the pointed cell,
at least 140 ms apart, while no contacts are active. Cancellation clears
the preview transform without changing the view.

The adapter sends browser numbers as raw binary64 words. A Fe derive
writes and restores the same opaque gesture snapshot in declaration order.
The adapter commits the result of a pointer down after successful capture.
It interprets temporary CSS offsets and scale in units of 2⁻²⁰ and sends
committed cell operations to the perturbation renderer. The continuous
camera fold is still available for clients using that coordinate model.

Run `node check-input.mjs DIR` from this directory with the built camera
module and manifest. It checks 500 seeded gestures against an independent
grid and logarithm calculation, wheel boundaries, failed installation,
capture refusal, duplicate and late delivery, and teardown. See the
WebIDL catalog README for the pinned DOM surface and negative control.

## Original explorer acceptance

The target is the root viewer from micahscopes/fe-mandelbrot at
9409d6b3042036b5ac106adcd2467c0d108d3a77. Use its published program
as a differential control. Build both Wasm modules as above, then run
from the Fe checkout with MB2 pointing to the original Git repository.

```sh
git -C "$MB2" show 9409d6b3042036b5ac106adcd2467c0d108d3a77:artifacts/renderer/module.wasm > "$out/mb2-original.wasm"
node demos/orbit/perturb/check-explorer.mjs "$out/mb2-original.wasm" "$out/orbit_camera.wasm"
node demos/orbit/perturb/probe-home.mjs "$out"
```

The first check compares the exact home camera and automatic square
extent against the original Wasm. The depth check uses the doubling rule
in its policy.fe. The second check evaluates a 3 by 3 stencil at offsets
of zero and plus or minus half the original zoom. The interval oracle
checks both the exact expansion and coordinates rounded to 96 fractional
bits. Agreement at these points does not establish whole-frame accuracy.

The deep sample export uses a flat 33-word magnitude and an explicit
iteration bound. It serves as a slow acceptance check. It is unsuitable
for an interactive pixel loop. The page renderer still uses its previous
camera protocol, per-frame limit and precision ladder.

### Square deep-grid probe

The experimental explorer_frame Wasm export and explorer_pixels GPU
entry share the same record traversal as the older discrete view. Their
fourth header word is the binary32 zoom. Do not mix producers and kernels.
The grid is axis-aligned. A power-of-two side and a sufficiently large
zoom exponent allow exact sample offsets on the Q96 grid. The test
converts the original full expansion to a Q96 center and verifies every
decision against **both** centers. It refuses an inconclusive interval
or a pending GPU result.

Build orbit_camera and perturb_reference as above. Run the fe-gpu
perturb_probe test with FE_GPU_OUT_DIR pointing to the same directory.
From this directory, run the following commands.

```sh
lean Norm.lean
node check-grid.mjs "$out" 32 > "$out/grid.js"
```

Evaluate the emitted async function once in a hardware WebGPU context.
The probe uses the generated word and WebIDL bindings. It transmits
the available reference, the first 64 edges, no edges, then the whole
reference again. The generated 4-limb product expands one row at a time.
The independent oracle checks all 1024 counts at depth 1856. No colour
or interaction equivalence follows. The 2048-square backing would need
multiple dispatches under the current queue limit.

The error update needs an upper bound for the center magnitude. Round
both component magnitudes upward in Q13. For any positive estimate t,
the ceiling of (x² + y² + t²)/(2t) bounds the Euclidean norm. Norm.lean
checks the inequality and numerator capacity. It does not prove the GPU
implementation, the reference recurrence or the camera conversion.

For the published startup preview, pass the archived overview.png after the page argument. This optional asset is the settled 448 × 320 default canvas captured with toDataURL on release 69531b995a. The exporter pins its SHA-256. When changing the opening view or palette, omit the asset until a new capture matches the completed render. Check that a saved orbit fragment skips the background, and that a camera change or first paint clears it.

The separate explorer probe uses explorer_pixels.wgsl and one shared reference per requested range. Generate a browser function with `node demos/orbit/perturb/check-grid.mjs "$out" 32` for all 1024 counts or use 2048 for three sampled windows only. Each compares one dispatch with an uneven split, checks shorter reference prefixes and invalidates the epoch at the first completion. Append scale or depth to the 2048 command for width or iteration sweeps. These timing modes check the first eight counts and report unresolved totals. The depth sweep restarts from zero each time. It measures dispatch through readback and does not measure checkpoint overhead.

Use the slice mode of check-grid.mjs to exercise explorer_slice.wgsl. At each boundary the Fe shader retains an exact signed difference and a radius in the original fixed-point representation. It recovers the previous reference point by cursor and switches to absolute iteration on the first missing edge. The two banks are private to one range. Each contains the result and cursor planes followed by twelve words per pixel. The intermediate result zero means still active. Only the final plane is returned to the caller. Fault status is checked on every submission.

Use `node demos/orbit/perturb/check-grid.mjs "$out" 2048 cadence` to generate the browser timing function. This mode compares the same 4096 counts across eight runs, checking the first eight independently. The first callback interval includes setup of the reference. Dispatch time excludes that setup and includes all maps. Cancellation is checked separately in slice mode.

The preview mode runs a direct fixed-point Fe preview at the original budget. The host asks for zero reference edges. Fe generates the retained radix-8192 diagonals of the complex square at compile time. One guard column feeds seven fractional digits and a signed integer digit. Each signed column fits in 32 bits since at most 16 products of digits of magnitude at most 8191, an input digit and the incoming carry contribute. Biasing by 2³¹ before shifting implements signed floor. Norm.lean checks the tail inequality, local charge, outward rounding and rescaling under their stated hypotheses. It does not verify the compiler or the entire kernel.

Run check-grid.mjs with arguments `"$out" 2048 preview` for sampled checks and additional timings, or `"$out" 2048 compare` for a full comparison of 64, 128 and 256 square grids to the Q96 GPU path. The full comparison uses one preview dispatch and up to sixteen reference windows. It requires the control to resolve all pixels and allows at most one per thousand pending previews on these fixtures. PENDING is never a colour or a completed count. Route it to a higher precision pass before final presentation.

The direct preview rescales its outward radius from Q86 to Q73 and then Q60. The Q26 escape check includes this radius in its comparison margin. resolvedPreview snapshots the view, dispatches a zero-edge preview and calls Fe explorer_retry only on pending indices. This direct Q96 computation shares grid_delta with the GPU path and repeats the enclosure at Q192 for any remaining uncertainty. If this too fails the page reports the absolute pixel index. Supersession is checked around retries. The first retry lazily opens a dedicated worker with its own instance of the already compiled Fe module. An AbortSignal can terminate in-flight Wasm. Changing only the epoch discards a late reply. An interrupted worker is replaced on demand. The comparison probe records timer ticks during retries and an asynchronous abort before checking three more complete runs. Run `node demos/orbit/perturb/check-worker.mjs "$out"` for controlled lifetime, cancellation and malformed reply tests. This worker serves the deep preview only.

Run `node demos/orbit/perturb/check-sparse.mjs "$out"` for independent interval replay of the original 30 retry positions and pixel 31920 on the 844 grid and invalid-index controls. The 2048 compare mode now verifies the final counts, the exact set of retry indices, nonzero range offsets, cancellation at retry and three warm repetitions. Complete timings include readback and retries, excluding shader setup and presentation.

### Deep opening preview

Run `node demos/orbit/perturb/deep.mjs "$out" > "$out/deep.html"` with the camera Wasm, perturb_reference Wasm and manifest, and matching explorer_preview.wgsl. The exporter reads the home preset through the camera Wasm and rounds its exact expansion to the Q96 grid. The page starts at that location and keeps a signed Q96 centre as the camera moves. Auto fills the viewport with a centred square sized by the Fe camera up to 2048 physical pixels. Choose 64, 128, 256 or 512 for a fixed target. Pass a second argument to deep.mjs for the pinned 256-square home PNG captured from the same Fe renderer. It fills the canvas during pipeline setup. Without it the page starts with a live 64-square preview. Fe schedules previews at 64 and 192 when they improve on retained detail, then fills interleaved sample lattices of at most 65536 points across the visible crop. Fixed targets cover the whole square. In explorer.fe, each Preview replaces the field, Samples replaces just its lattice, and Complete ends the sequence. Every visible target point belongs to exactly one lattice. The host may combine closely spaced writes into one fade. Interrupted work leaves the projected image in place until a current result arrives. Run `node demos/orbit/perturb/check-refine.mjs "$out"` to verify all 2048 sizes with four starting resolutions. Timings start at the grid request after pipeline setup and end at the canvas write.

An escaped preview or retry word has the iteration in the upper 16 bits and the fractional offset 4/|z|² in Q16 in the lower bits. Zero means interior at the budget and all ones requires a retry. Only the display phase is approximate. The worker runs Fe explorer_lab and explorer_display and reuses display conversions by packed Lab value within each image. The original five OKLCH anchors, smoothstep and shortest arcs are evaluated in signed fixed point. The intermediate is packed as 12:10:10 OKLab for future filtering. The browser copies RGBA into ImageData.

Run `node demos/orbit/perturb/check-colour.mjs "$out"` for one full cycle at 256 samples per iteration plus the interior. This compares against a floating-point transcription of the original palette and transfer functions. The grid and sparse checks additionally compare the smooth offset with an independent high-precision orbit. Drag to pan, tap to double magnification, scroll to zoom continuously or use two pointers to pan and scale. The camera maps raw browser inputs to a new binary32 span, integer centre, iteration budget and a temporary placement of the last image. Home restores the exported preset. The smallest span is 2^-62 so a 2048 grid has exact half-pixel offsets. Other grid sizes round each signed offset once to Q96. The current axes remain horizontal and vertical. Rotation, saved views on this route, AA and filtered reprojection remain open.

Run `node demos/orbit/perturb/check-motion.mjs "$out"` for a replay against independent BigInt plane coordinates, including all three wheel modes, grab and release, reanchoring on a pinch, cancellation and zoom bounds. The deep exporter also requires the matching orbit_camera.manifest.json.

## Ordered sampling on the continuous camera

A Fe refinement plan gives the browser an overlap permission along with
the grid. The first complete image and previews take priority. After that,
disjoint grids may use two slots. One is in WebGPU, the other in the
precision and colour worker. The browser waits for the current readback
before issuing the next one. A result always passes through the same
precision check before display. A new camera invalidates the old epoch.
The adapter drains a submitted successor before handing off the queue.

Run `node check-ordered.mjs` in this directory for cancellation and
failure cases. In the served browser, load check-pipeline.js and compare
`await checkPipeline('/',3,true)` with `await checkPipeline('/',3,false)`.
The first call ignores overlap permissions. Repeat in reverse order.
The pixel hashes, area and retry counts must agree. The timings include
host work through the final canvas write and exclude pipeline compilation.
Individual stage times overlap, so adding them overstates elapsed time.

## A dual-number reference for distance and perturbation

Build the two Wasm ingots above, then run
`node demos/orbit/perturb/check-distance.mjs "$out"`.
[distance.fe](../fe/perturb_reference/src/distance.fe) is a Wasm experiment.
The live preview still evaluates pixels directly.

The generator evaluates `plus(square(state),parameter)` on dual expressions.
A pending square lets the addition reuse the Q96 fused orbit step and
its rounding defect. The tangent follows D₀ = 0, D′ = 2zD + 1.
CTFE also builds the reduced logarithm polynomial. The view supplies
the coordinates, so orbit values and derivatives are computed at runtime.

* `distance_sample` uses the ordinary disk check to stop, then estimates
  |z| log |z| / |D| at first escape. A successful escape emits the real
  and imaginary derivative mantissas biased by 2²⁹, their common scale s,
  and the distance mantissa. Divide the unbiased derivative words by
  2²⁸ and multiply by 2ˢ. Divide the distance word by 2²⁸ and by 2ˢ.
  Zero means no escape in budget. The all-ones return means unavailable.
* `distance_prefix` emits Q96 reference coordinates and the same derivative
  at power-of-two checkpoints. For a block starting at zero, the input
  displacement is zero and the coefficient multiplying Δc is D. The test
  compares that linear prediction and its tangent with nearby orbits.

The test uses central differences at ±2⁻²⁴⁰ with 1,024 fractional bits
and checks the escape decision with interval arithmetic. The timing
comparison alternates direct retry and distance calls on the same grid.
The derivative is approximate, especially after cancellation. It carries
no certified error bound. The sample test does not justify skipping a
block, inferring a common colour, or declaring an interior region.

## Adaptive opening blocks

Run `node demos/orbit/perturb/check-block.mjs "$out"` on the same Wasm
build. The Fe generator specializes its dual step for a second arithmetic
provider. This one retains Q96 product tails for outward rounding. The
planner instantiates linear and quadratic orders at compile time. It
chooses a cut at runtime because both the camera and orbit affect it.

For an offset h from the anchor, the model after a cut is
Z + B h + C h² with derivative B + 2 C h. The linear variant sets C to
zero. Both begin at zero. The coefficient updates in exact arithmetic are

~~~text
Z' = Z² + c
B' = 2 Z B + 1
C' = 2 Z C + B²
~~~

The planner tracks an absolute radius E for the orbit and F for the
derivative over the whole rounded pixel grid. It compares E with
`2^(-orbitBits)` and F with the larger absolute component of B scaled by
`2^(-slopeBits)`. The second test is relative to the anchor coefficient.
It does not bound relative error near a zero of the pixel derivative.
For the quadratic order let R bound |h| and L = |C| R² + E.
The discarded square contributes at most L (2 |B| R + L).
Half its derivative contributes at most L |B| + (|B| R + L)(2 |C| R + F).
The implementation also charges the transported errors and local
roundoff. It checks the entire disk against escape at every step.
An ambiguous decision or arithmetic failure stops candidate construction.

The Wasm diagnostic returns the last acceptable cut and its coefficients.
The batch control shares one cut across 64 positions including corners.
It applies the polynomial with a fresh error charge, resumes direct
iteration with that disk, and requests retries on ambiguity. The independent
check follows the orbit and derivative with 1,024 fractional bits, checks
both error radii and compares the final escape counts to interval iteration.
It rotates five strategies through five timing runs, including planning
and direct retries. An unchanged iteration budget isolates camera scale.
The batch measures escape counts only. Final distance shading, interior
block composition, GPU execution and the live viewer are separate work.

## Quadratic opening on WebGPU

The experimental explorer_opened entry accepts an optional Opening record
after the ordinary frame header. The Wasm planner and the shader derive the
same layout with Walk. Fe evaluates Z + (B + C h) h, carrying an outward
radius through the Q96 products and the Q91 conversion. The normal
certified loop resumes at this cut. A failed evaluation restarts at zero.
The host retains one immutable expansion keyed by all camera words and
the exact grid side. A new frame never reuses a cut for another grid.

Build perturb_reference and run perturb_probe as above. For the experimental
bundle use `node deep.mjs "$out" --opening > "$out/index.html"` from this
directory. The normal export uses the smaller direct shader. Run
`node check-opening.mjs "$out"` and evaluate the emitted async function in
a WebGPU browser. It compares six full grids, a sparse grid per view,
48 independent interval samples and final palette bytes. The timer
includes retries and excludes colour conversion.

A 52-bit radius budget generated 88 extra CPU retries at 256 times the
opening magnification. The tighter 76-bit policy with at least 64 skipped
steps avoided extra retries in these six views. At 2^16 through 2^28 times
the opening magnification, warm 128-square batches fell from about 40 ms
to 32 ms on Slab RDNA 3. First-use planning costs about 20 ms per view.
At 2^12 two smooth fractions differed by at most three Q16 units. All
98,304 escape counts and display pixels matched. These small controls
do not establish a win for every camera, shader startup or phone.

### Distance shading

Build the home viewer with `node deep.mjs DIR DIR/home.png --switch > DIR/index.html`.
DIR holds both explorer_preview.wgsl and explorer_distance.wgsl, the Fe
Wasm modules and manifests, and the two pinned 256-square captures
(home.png and distance.png). Open `/?shade=distance` for the experimental
mode. The header button switches modes while retaining the camera link.
Only the selected pipeline compiles.

The GPU transports the parameter derivative with the orbit, starting with
the derivative of the opening polynomial when the certified prefix applies.
Fe CTFE prices three versus four products for each complex derivative step.
The preview encodes an approximate exterior distance in log space. The
Wasm colour worker maps it into the palette. Uncertain points still use the
escape-time retry. Escape decisions are independent of the colour estimate.
Generate the Slab differential check with `node check-opening.mjs DIR --distance`.

### Measuring the orbit separately

From this directory, pipe `node check-opening.mjs DIR --distance | node profile.mjs`
and evaluate the resulting async function on an isolated WebGPU page with
timestamp-query. This diagnostic uses raw JS and WGSL for timing and the
comparison texture only. The input shaders, camera and palette come from
the Fe build. It times one 128² dispatch per request with no pending points
expected at home. It checks the two count grids agree. GPU time excludes
upload and readback. Dispatch includes both. Colour includes worker messaging.
The texture test uploads the returned samples again and reads back RGBA,
so wall time is specific to that experiment. Baking and pipeline creation
are outside the texture measurements. The 32 KiB texture represents distance
exactly. Escape uses a truncated phase for comparison only.

From the Fe root, `sh demos/orbit/perturb/check-dual.sh PATH_TO_FE` tests
complex dual multiplication with the December sparse Clifford control
(requires its git object locally). The browser does not evaluate that table.

### Scheduling evidence

[Synaptic Spiral's deep-zoom study](https://synapticspiral.nz/mandelbrot-gpu-deep-zoom-performance.html)
motivated alternating paired runs, separating host latency from device
time and measuring the three-product trick. Their M4 experiment used
different precision, iteration budgets and repair policy. Orbit's Slab
test times the tangent multiply in a Q91 orbit. The direction of a
performance result need not transfer across representations.

[Deep Zoom](https://mathr.co.uk/web/deep-zoom.html) distinguishes
a general block acting on an incoming delta from an opening at zero.
[Deep zoom theory and practice](https://mathr.co.uk/blog/2021-05-14_deep_zoom_theory_and_practice.html)
explains the reference, perturbation and series approach. The current
linear and quadratic openings certify only a prefix. Repeated blocks must
bound the incoming delta, all intermediate escape tests and tangent error.
Use the same cut for the derivative and the value.

Pipe the generated distance comparison into
`node profile.mjs --pair A.wgsl B.wgsl direct` for two escape shaders
or use `opening` for two opening-aware shaders. The script alternates
order, compares all packed words including retry flags, and records
one warm-up pair followed by six timed pairs per view. Check both GPU
and dispatch medians. The benchmark excludes frame preparation, repair
and presentation. For the product experiment, specialize the same
Slope.advance with three_products true and false, keeping the norm fixed.
