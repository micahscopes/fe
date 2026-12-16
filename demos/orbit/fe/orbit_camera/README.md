# Pure orbit camera

Use the `orbit_camera` ingot from the WebAssembly adapter. `init(reference, size)` fits the
reference rectangle, and `init_from_address` additionally tries the three camera parameters.
`step(state, event, time, reduced_motion)` consumes one event and returns the next state. Forward
events in delivery order on a common monotonic millisecond clock. The mobile adapter forwards
box-relative binary64 coordinates (`clientX - rect.left` and `clientY - rect.top`), then calls
`point_from_client(x, y, 0, 0)`. A box goes through `box_size(width, height)`.
Each of these arguments, `time`, and the wheel delta go in as the raw bits of a browser number
in a `u64`. For example, a JavaScript `DataView` can write the number as binary64 and read the
same bytes as an unsigned 64-bit word in the same byte order. `number_from_bits` returns units
of 2⁻⁸⁰ for geometry and time. `Camera.re`, `Camera.im`, and `Camera.u` are integers in units
of 2⁻⁹¹. `Reference.camera.u` is twice the reference half pixel, and reference dimensions are
whole pixels. `orbit_reference()` gives the reference matching the current fixture.

| Event | Payload in Fe declaration order |
| --- | --- |
| `PointerDown` | pointer ID, position, whether the pointer type is mouse, raw button |
| `PointerMove` | pointer ID, position |
| `PointerRelease` | pointer ID, whether it was pointerup. Pointer cancellation and lost capture both pass false |
| `Wheel` | position, binary64 deltaY, deltaMode, ctrlKey |
| `Key` | UTF-8 bytes of key packed into a big-endian unsigned integer, shiftKey. An empty or oversized key may be sent as zero |
| `Resize` | freshly measured CSS box size |
| `SetCamera` | the camera supplied through the test API, clamped by the fold |
| `ZoomIn`, `ZoomOut`, `Reset`, `ShowReference`, `Tick`, `Settle` | no additional payload |

Read `state.view`, `state.reset`, `state.following`, `state.reference_mode`, and
`state.interacting` after each step. Keep the rest of the state opaque in the adapter. An adapter
that serializes state to scalar words must preserve the entire state between events, including
the contact and animation fields. The Fe struct layout is internal to the ingot. The host can
read each camera coordinate as signed two's-complement words or split its signed magnitude into
renderer fields without rounding.

Apply the requests from the most recent step.

- Capture the incoming pointer on `capture_pointer`, and prevent the key default on `key_handled`.
- Invalidate the saved frame on `clear_frame`. On `redraw`, update the view and replace the active
  render job using the latest camera state and renderer capabilities.
- Keep at most one animation frame pending while `tick` is true. Deliver `Tick` with the frame
  timestamp. Deliver `Settle` at `settle_at` when `arm_settle` is true and replace any pending
  settle timer. An early `Settle` requests the same deadline again. The deadline is in the same
  2⁻⁸⁰ millisecond units as geometry and time.
- On `sync_address`, use the existing history scheduling. Encode `ref=1` in reference mode,
  omit camera fields while following the fitted view, and otherwise use `encode_camera(view)`.

At boot the host forwards the first values selected by `URLSearchParams` for `re`, `im`,
and `u`. Pass their decoded UTF-8 bytes in `AddressPart`. Use length zero for a missing
parameter and a length greater than 28 for an oversized parameter. `decode_camera` returns
`None` for a malformed or unusable address. `init_from_address` falls back to the fitted
view in that case. The Wasm adapter receives the decoded `ref` value and dispatches
`ShowReference` for `1`. The host keeps ownership of
the fragment delimiter and unrelated parameters. Use the first `Address.len` bytes of the
canonical ASCII query emitted by `encode_camera`.

The fold keeps two contacts in insertion order and computes each move from the most recent
anchor. Resize and contact changes rebase at the current view. CSS offsets round on the
1/65536 pixel grid. Scale factors round on the 2⁻²⁰ factor grid. The resulting integer camera
and address use exact arithmetic. Input conversion retains 80 fractional bits for browser
geometry and millisecond time, with a bound of ±2³⁰ on CSS coordinates and box dimensions.
The fold evaluates norms and exponentials with bounded integer arithmetic, so arbitrary
binary64 inputs near a rounding boundary can differ from a particular browser's floating-point
evaluation. The tests pin the camera fixtures, representative arithmetic thresholds, and
event sequences.

## Render jobs

Keep one `PresentationPolicy` for the renderer lifetime, across backend changes. It owns
a `JobPolicy` and forwards band scheduling and acceptance. Pass the camera's
`reference_mode` and `interacting` flags, current camera and fitted `state.reset.u`,
measured CSS box, raw binary64 DPR, active backend and effective dispatch capacity in pixels
in `JobInputs`. Fe selects the fixed reference job first, a coarse job while interacting,
or a settled job otherwise, including when the camera is already settled at startup. A
promoting settle uses a new start with the updated camera state. Use the result's `actual`
dimensions for allocation and its centre and half pixel for rendering.

Live iterations follow `min(1024, 128 + round(40 × log₂(max(1, reset_u / camera.u))))`.
Both scales must be positive, and the fitted scale must be below 2⁹³, which covers the
reference fitted to every supported box. Fe uses a 2⁻⁸⁰ ratio grid and 40 fractional log₂
bits before rounding half up. The fixed-point truncation can move a limit boundary near a
half step relative to binary64. The tests pin scale pairs on both sides of the first increase
and the final round-up to 1,024. Reference mode uses its fixed limit independently.

The settled GPU fit uses the measured CSS aspect, with ceilings of 1,048,576 pixels and
134,217,728 pixel-steps. Coarse GPU uses a base budget of 524,288 pixels and the same work
ceiling. Wasm uses 65,536 pixels and 8,388,608 pixel-steps. Live dimensions fit within 4,096
pixels per side and live limits range from 128 through 1,024. Coarse fitting reduces both
sides by four. Reference uses 224 × 160, the fixture camera and 128 iterations.

CSS sides are clamped to 1 through 2³⁰ pixels. Decode DPR on the 2⁻⁸⁰ grid, truncating toward
zero, saturating at 2⁴⁶ and using 1 for an unusable or nonpositive result. The device request
multiplies the measured CSS side by the decoded DPR and rounds to the nearest integer, with
half ties upward and a minimum of one. Settled GPU uses this request as its density cap.
Coarse and Wasm fits round CSS sides to whole pixels with half ties upward first. Their
density cap is the floor of the rounded CSS side times the decoded DPR divided by the
mode's reduction (four for coarse and one for settled Wasm). The intermediate products
use fixed-point integers. Coarse and Wasm retain the browser's rounded CSS geometry and
budget formulas, with possible one-pixel differences at binary64 rounding boundaries.
For a 200 × 100 box at the binary64 value of 1.2, the request is 240 × 120, the uncapped
Wasm settled fit is 239 × 119, and the density-limited coarse fit is 59 × 29.

The stage represents magnitudes strictly below 8,192 in units of 2⁻⁹¹. A live job is
rejected if its half pixel is zero or outside that range, or either centre coordinate
plus or minus its outermost pixel offset falls outside the range. Each band centre
lies between those extrema.

Ask for a band with `next_band(epoch)`. Fe targets 2,097,152 pixel-steps in the first
band, then adjusts based on elapsed microseconds passed to `complete` with the original
band. Zero keeps the previous preference. The target is 24 ms for GPU and 8 ms for Wasm.
Each dispatch fits the device capacity, 262,144 pixels and 33,554,432 pixel-steps.
The last band truncates to the remaining rows. A device that cannot render one row
gets no job.

Use a completion's data only when `complete` accepts it. Change backend on a dispatch
failure only when `fail(band)` accepts the original epoch, first row and row count. An
accepted failure consumes the pending band and invalidates the frame. Reset invalidates
pending readbacks and completed frames while preserving the epoch counter. Every successful
start uses a fresh epoch, including replacements with identical geometry. A rejected start
also invalidates the previous frame.

## Presentation

- Pass `PreviewTransition::Discard` to `start(input, transition)` for ordinary
  replacement. On settle, `Retain(coarse_epoch)` explicitly permits reusing that
  completed, presented coarse preview. Fe requires the same camera, fitted scale, measured
  box, DPR bits and backend. Check `retained_preview(new_epoch)` for the accepted source.
  Invalidate the policy on device loss or resource replacement.
- Call `begin(epoch, time_ms)` when the current job is ready and all accepted pixels
  are assembled. A ready job with no compatible preview receives a direct presentation
  ticket immediately. For a coarse job, consume its direct ticket after any preview
  filtering succeeds and at publication. The accepted coarse epoch then names the
  reusable filtered image.
- For a retained preview, the first ticket starts at progress 0. Feed subsequent
  `tick(epoch, time_ms)` calls while `wants_tick(epoch)` is true. Use an integer count
  of whole milliseconds from a monotonic clock, with no wrap during a fade. The first
  presentation timestamp starts a provisional 160 ms linear fade. Equal or decreasing
  timestamps are ignored. Before 160 ms, progress is the floor of elapsed milliseconds
  times 255 divided by 160. At or after 160 ms, the ticket calls for direct presentation
  of the unfiltered sharp frame with progress 255 and no preview source.
- Keep the original ticket across asynchronous passes and call `present(ticket)` at
  publication, after successful status and with the correct generation-scoped resources.
  Each newer accepted tick supersedes an earlier pending ticket. Only the latest ticket
  can publish, once. This also applies when the sharp endpoint supersedes a pending blend,
  or reset or replacement invalidates a pending presentation.

The generated browser bridge still needs to bind tickets to resources across awaits,
observe pass status, keep superseded resources alive until work drains, and publish only
after acceptance. Browser callback delivery, exact endpoint bytes and device settle latency
require integrated checks.

## Wasm result acceptance

Build this ingot with the Wasm backend to export the scalar checks below. Pass `u64`
arguments and results as JavaScript BigInts. Recover an unsigned return with
`BigInt.asUintN(64, value)`. Success checks return Wasm `i32` 1 or 0.

- `orbit_next_epoch(previous)` issues the successor, with 0 for exhaustion. Preserve
  the last issued value when clearing the active epoch. An active epoch of 0 means
  the frame was invalidated. `orbit_is_current(active, epoch)` tests the current generation.
- `orbit_accept_band(active, pending_first, pending_rows, epoch, first, rows)` checks
  the original dispatch tuple against the current pending dispatch. Pending row count 0
  means the slot is empty. Use the same check before reporting a dispatch failure.
- `orbit_accept_presentation(active, ready, pending_epoch, pending_preview, pending_time_ms,
  pending_progress, epoch, preview, time_ms, progress)` checks an entire presentation
  ticket. Pending epoch 0 means the slot is empty. Preview epoch 0 means direct presentation.

Use the current pending tuple and the callback's original tuple at the point of
acceptance. Clear the slot on acceptance before using the result or awaiting again.
An accepted failure also clears the active epoch. The exports are pure, so the host
retains the epoch counter, readiness and pending tuples between calls. The typed
`PresentationPolicy` owns those values when used directly in Fe.

Run `fe test --backend wasm demos/orbit/fe/orbit_camera`.

## Frame callback ownership

The Wasm module now imports `env.sys_wasm_log_u64` for animation commands.
Only `orbit_watch_frame(active, owner, registered, handle)` emits commands.
A current owner without a registration emits a request carrying the
owner's 64-bit epoch. An obsolete owner with a registration emits a
cancellation carrying the browser handle. The other two cases emit
nothing. Zero is a valid handle. Epoch zero is inactive.

`orbit_tick(active, owner, begun, start, last, now)` takes whole
milliseconds. Code 0 retires an obsolete delivery, 1 requests another
tick, and 2 through 257 encode an accepted sample plus two. The typed
presentation policy and this boundary share the clock rules. Equal and
backward timestamps leave the previous accepted sample unchanged.
A frame registration can complete once even if the browser reuses its
handle. The adapter keeps the callback identity separate from the
handle and the owner epoch.
