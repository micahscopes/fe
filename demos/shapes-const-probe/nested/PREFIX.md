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
