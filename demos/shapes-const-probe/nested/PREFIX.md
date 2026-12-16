# One transport for scan and transform

The meaning is the exclusive left scan plus the total, as in LScan.
For each doubling step, a position in the right half of a block needs
the left half's total followed by its current prefix. All positions in
that right half request the same total. A position in the left half
retains its own value. After four rounds shift once to obtain the
exclusive prefixes, keeping the last inclusive result as the total.

The shared exchange.transport operation converts this logical route to
physical reads under a bijective ownership layout. The NTT uses the same
operation for changing butterfly ownership. Here each layout is stable
across rounds. The prefix route exercises broadcast, which is legal for
reads even though it would violate exclusive ownership for writes.

For two words per lane and two abstract groups of four lanes, Fe CTFE
derives these scopes. Each column names the smallest partition containing
every read for that round.

| ownership | half 1 | half 2 | half 4 | half 8 |
|---|---|---|---|---|
| adjacent | lane | group | group | whole tile |
| interleaved halves | group | group | whole tile | whole tile |

This is a communication requirement. Hardware subgroup membership,
availability and the price of the initial and final layout still need
separate evidence before selecting a GPU implementation.

Run `fe test --backend native .` here. The ordered_scan_plans test checks
both placements against a sequential affine recurrence, a blocked scan
and the left, right and bush definitions across three cost selections.
Run `lean Prefix.lean` to check one-round transport for any binary
operation and the exact ordered lists of contributing indices in the
four-round mathematical model. The proof assumes the transport equation
and does not certify the Fe compiler or hardware synchronization.

## GPU interpretation

The portable exchange interpreter takes four rows per 64-lane workgroup.
Each affine map is one logical value. Its multiplier and offset arrive
in separate 64-word planes. Arithmetic is modulo 65536. A packed word
puts the multiplier in the low 16 bits and the offset in the high 16.
The largest offset intermediate is 65535² + 65535, below 2^32.

The two slots of an abstract lane in the table above are separate
invocations in this implementation. Each invocation has one packed
value and one operand. Fe CTFE composes the inverse placement with
the first gather, uses the physical reads for the remaining levels,
then converts the final inclusive values to the exclusive sequence
and a broadcast row total. Each round publishes the value and the
identity. A self request uses the identity as its left operand.
Port indices are checked against 32 before conversion to u32 in CTFE.
The scalar runtime conversion through downcast_truncate currently
reaches unsupported u256 in GPU lowering.

Both layouts use five shared-memory exchanges with the same two barriers
per round. No hardware subgroup or barrier reduction is claimed.

Run the fe-gpu shapes_matrix test prefix_exchange with FE_GPU_OUT_DIR set.
It checks two workgroups against a sequential wrapping u16 recurrence.
Load ../compact/check-tile.js and check-prefix.js in a WebGPU context
and pass the text of adjacent_round.wgsl and interleaved_round.wgsl
to checkPrefix. It recovers each prefix from its action on zero and one
and checks both planes, guard, status and short buffers. On AMD RDNA 3
each layout passed 131 workgroups (524 rows, 16,768 output words) and
both short-binding cases. Prefix.lean addresses the logical operation
and transport law. Packing and shader execution have differential tests.

## Choosing a layout at each boundary

A consumer can distinguish equal mathematical results by how their words
are placed. The best way to produce the result depends on that consumer.
For example, the cheapest final layout of this transform costs 88 units
but the natural-order reader needs a different layout. Retaining only the
88-unit path would discard the best path to natural order.

The generic Fe const function `parallel_plan::path::paths` starts from a
specified entry and returns a best priced path to **each** exit. A state
must capture every fact observable by the remaining computation. An
unpriced legal path makes only the exits it can reach incomplete. A
forbidden edge contributes nothing. A free edge is legal and priced.
The depth bound and 32-bit edge prices keep accumulated work within
64 bits. Equal work favors the lower predecessor ID, comparing from the
last cut back to the first. Retaining one priced path per state is sound
for additive work when substituting equal states preserves all suffixes.
This model does not predict overlap or shared execution costs.

The two clients in src/layout.fe use the same planner and transport
operation. They charge zero for a local word, one for movement inside
a four-lane partition and nine for crossing partitions. These abstract
prices test compositional choices. The portable shader still uses shared
memory for all rounds. It makes no assumption about hardware subgroup
width or membership.

| Client | Required exit | Selected exits after each layer | Work |
| --- | ---: | --- | ---: |
| Ordered scan | 0 | 0, 0, 0, 0 | 160 |
| Ordered scan | 1 | 0, 0, 1, 1 | 237 |
| Ordered scan | 2 | 0, 2, 2, 2 | 164 |
| F17 transform | 0 | 1, 2, 0, 0 | 156 |
| F17 transform | 1 | 1, 1, 1, 1 | 92 |
| F17 transform | 2 | 1, 2, 2, 2 | 88 |

Layout IDs are local to each client. Scan moves individual values.
The moving_round test requests interleaved halves at exit 1 before
the separate exclusive shift and total broadcast. Those final reads
are outside the four-layer price. The current and left inputs can
both change lanes. Equality of their sources indicates a left identity.
Comparing the left source with the destination instead would be wrong
after a move. The two original fixed layouts use the same port builder.

The transform moves whole ordered pairs. The moving_ntt test requests
natural order at exit 0. Fe derives each logical phase from Bush<2>,
places its factors at the current physical owner, runs Pair.fft and
transports both outputs to the next layout. Eight independent transforms
share one workgroup. Each input and output uses two 64-word planes.

Run the native Fe tests in ingots/parallel_plan and here. The publication
test checks a child costing 2 with a publication cost of 9 against one
costing 5 ready to publish. It also tests ties, unknown and unreachable
alternatives and a sum exceeding 32 bits. The exhaustive_layouts test
enumerates 81 paths per client. It uses direct insertion for the
transform and block endpoints for scan.

Run the fe-gpu shapes_matrix prefix_exchange test with FE_GPU_OUT_DIR
set to an output directory. It checks all ten shaders through Naga and
Vulkan. For WebGPU load ../compact/check-tile.js and check-prefix.js
then call checkLayouts with the text of moving_round.wgsl and
moving_ntt.wgsl. The independent transform oracle evaluates the
polynomial by Horner's rule. Each kernel passed 131 workgroups on
AMD RDNA 3, covering 16,768 output words and two short-binding cases.

## Separating layout from literal placement

The original moving_ntt reads four fields by indexing one CTFE constant.
local_ntt names the same constant once before the first checked operation.
table_ntt passes it to a helper. packed_ntt stores each pair of F17 factors
and each pair of successor addresses in four bytes of a single word.
The packer checks the range of every field at compile time. fixed_ntt
uses the same packing with an identity layout throughout. For scan the
packed format uses two bytes per word. fixed_round keeps adjacent owners.

From this directory, after emitting the ten shaders with prefix_exchange,
generate two async functions for a Chromium page with WebGPU timestamps.

```sh
node time-layout.mjs "$FE_GPU_OUT_DIR" 1024 forward > forward.js
node time-layout.mjs "$FE_GPU_OUT_DIR" 1024 reverse > reverse.js
```

Evaluate each function with DevTools and save its returned object as
forward.json or reverse.json. Run
`python3 layout-report.py forward.json reverse.json`. The report checks
adapter family, shader hashes, group count and exact sample order before
pooling the two runs. Each run warms up twice and rotates eight kernels
over 16 blocks, reversing neighboring kernels on alternate blocks.
Every dispatch checks all 131,072 outputs against an independent oracle,
an extra sentinel and a fault word. The host uses the generated WebGPU
bindings plus direct timestamp instrumentation.

GPU timestamps cover a single compute pass of 1,024 workgroups. Each
workgroup runs eight independent size-16 transforms or four affine scans.
Host time starts at input upload after queuing the sentinel writes and
ends when the readback maps. This includes query resolution and readback,
excluding pipeline setup and CPU verification.

### AMD RDNA 3, Chromium WebGPU

With the same Fe source at 7001bc3231 and 1905f70779, the four
projections initially materialized four 128-word literals. Sharing
the literal left one initialization after three checked operations.
Moving the pure initialization to function entry recovered the speed
of the explicitly named Fe table. No fault check was removed.

To run all three versions together, append two directories to each
time-layout.mjs command above, first the original and then a sharing-only
export. To reproduce that intermediate control in 1905f70779, disable
the branch that pushes the first initializer to entry in
crates/gpu/src/simplify/tables.rs, retaining duplicate elimination and
renumbering. Omit the test assertion about initialization preceding the
first fault for this control. Each of four variants now runs in eight
blocks per direction. The two earlier exports supply moving_ntt.wgsl
unchanged. The other two kernels come from the current export.

| Same-session variant | Forward µs | Reverse µs | Pooled µs | Upload to mapped readback ms |
| --- | ---: | ---: | ---: | ---: |
| Original | 16932.191 | 16578.367 | 16675.529 | 19.85 |
| Shared at first use | 3816.080 | 4239.695 | 3816.080 | 7.15 |
| Shared at entry | 79.749 | 79.749 | 79.749 | 4.60 |
| Explicit Fe local | 80.210 | 79.769 | 79.890 | 4.10 |

In the eight-kernel run, only moving_ntt changed shader bytes between
the original and final versions. The final pooled GPU medians in µs were
80.030 for moving_ntt, 80.150 for local_ntt, 80.531 for table_ntt,
77.686 for packed_ntt and 77.585 for fixed_ntt. For scan they were
48.511 for moving_round, 48.251 for packed_round and 48.451 for
fixed_round. The moving and fixed packed layouts have very similar
timings. Both use the same workgroup exchanges even for cheap logical
routes. This does not validate the abstract routing prices as time
estimates. A useful next test changes the transport for local reads.

These results apply to batched small transforms on this adapter.
The shader text and timings do not identify the driver's machine-level
mechanism. See the compact experiment for a separate large transform.

## Trading compositions for depth

The four-round doubling route above is now the unique optimum at height
four under a simple rule. Joining two independent inclusive scans costs
one composition for every prefix on the right. The last right prefix
becomes the new total. The two children receive the same remaining depth
budget and can run concurrently. The CTFE function bounded_uniform
minimizes the sum over ordered binary trees. It assumes that a join's
legality and price depend only on its two child lengths. It does not
cover arbitrary scan circuits or costs that depend on placement.

The route compiler places each join immediately after its slower child.
It checks that each read extends a prefix by an adjacent interval from
the previous snapshot. The CPU interprets this route over a monoid. The
GPU table uses two addresses per lane and a final exclusive gather.
The guarded variant marks copies at the consumer of the previous row.
It still uses the same exchange phases. Counting useful compositions
alone cannot predict instructions issued by a wave.

Height.lean proves a lower bound for any such tree. Charge k units to
each leaf. Each right leaf has already paid one unit at the parent.
The remaining allowances therefore split into k on the left and k−1 on
the right. Charges of 4, 2 and 2 respectively certify the minima below.
The independent check-height.py replay recovers a witness from each
emitted table, checks the exact ordered letters in all outputs, and
counts trees by exact height and work. The Lean result covers the cost
model. Shader extraction and execution are checked separately.

| Maximum rounds | Useful compositions | Dense GPU µs | Guarded GPU µs |
|---|---:|---:|---:|
| 4 | 32 | 48.531 | 50.635 |
| 5 | 25 | 57.327 | 59.592 |
| 6 | 24 | 66.244 | 68.369 |

These are WebGPU timestamp medians on AMD RDNA 3 for 4,096 independent
16-element affine scans, 1,024 workgroups. Each variant ran 12 measured
blocks in each order after warmups. Wall medians from buffer writes
through mapping were 3.35–3.40 ms, excluding compilation and validation
of the returned words. Extra depth also increases the table size. This
experiment does not isolate barrier latency.

Set FE_GPU_OUT_DIR to an absolute empty directory and run the shapes_matrix
integration test filtered to prefix_exchange. From this directory run
`lean Height.lean` and `python3 check-height.py "$FE_GPU_OUT_DIR"`.
For each of forward and reverse, evaluate the function emitted by
`node time-layout.mjs "$FE_GPU_OUT_DIR" 1024 forward height` with the
corresponding order in a WebGPU browser. Supply the two returned JSON
files after the directory to check-height.py to verify shader digests
and reproduce the medians.

## Asking for one intermediate

A reader wants the inclusive prefixes within every group of four maps.
At index i it sees the ordered composition from 4 floor(i/4) through i.
The final result remains the ordinary sixteen exclusive prefixes and
the total. Composition order matters. Applying 2x+1 then 3x+1 gives
6x+4. Reversing those maps gives 6x+3.

Fe first scans each natural four-element shape in the law test. The
implementation uses block_cut to find where every interval has the
requested left endpoint and verifies the complete remaining cover.
The four-round plan supplies this value after round two. The first
part uses interleaved storage. Its reader sees natural order. The
second part uses adjacent storage, even when it resumes in a separate
dispatch.

The same parallel_plan::publication_choice as the NTT chooses the
route. One retained row costs sixteen packed words. Two late readers
share it. Fifteen words, an early reader or a cheaper boundary forces
the cut. The single-dispatch entry returns 17 final words followed by
16 checkpoint words per row. The boundary entry writes 16 checkpoint
words per row. The resume entry reads those directly and returns 17
final words per row. These kernels assign one row to each invocation.
The cooperative exchange kernels above have a different output contract.

### Reproduction

Run the shapes_matrix test scan_publication with FE_GPU_OUT_DIR set.
Run the nested native tests and lean Prefix.lean. Evaluate both
generated functions in a secure WebGPU context with timestamps and
save their results as forward.json and reverse.json.

    node time-publication.mjs "$FE_GPU_OUT_DIR" forward
    node time-publication.mjs "$FE_GPU_OUT_DIR" reverse
    python3 check-publication.py "$FE_GPU_OUT_DIR" forward.json reverse.json

The external probe uses the generated WebIDL host, with raw timestamp
query calls. It recovers each affine map from its action on zero and
one. Each sample checks every word, status and guard. The split path
waits for the checkpoint to be verified before resuming on the same
device buffer. Times exclude pipeline creation and initial poisoning.
Wall time includes upload, readback and the independent observer. The
two routes both serve a late reader. Only the boundary also allows an
early reader. GPU time sums pass timestamps. Each order discards one
warmup pair and alternates the next 24 pairs across three inputs.

| Slab AMD RDNA 3, 4,096 rows | GPU µs F/R | Wall ms F/R |
|---|---:|---:|
| Retained | 163.73 / 163.55 | 3.60 / 3.30 |
| Boundary and resume | 187.09 / 187.09 | 7.00 / 6.05 |

SCAN_NS uses rounded forward GPU medians for this batch size. The
reverse order is a separate check. Retention won 48 of 48 GPU pairs
and 47 of 48 wall pairs. This tests a choice between these two implementations only.

The checker replays the emitted route tables with ordered lists and
binds the measurements to exact shader hashes. Lean checks the ordered
block and resumed definitions in the free monoid. Neither check proves
the backend. The GPU regression also counts calls after the generated
blocks have been flattened. Each split shader has just one half of the
scan. The fused shader has both. These measurements use the reduced
boundary shader and include no samples from the earlier emission.
