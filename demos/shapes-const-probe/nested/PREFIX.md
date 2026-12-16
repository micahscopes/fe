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
