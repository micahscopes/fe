# WebGPU readback

Keep one state per reader, initially 2. Record the ticket returned by
`issue` before awaiting the map. Pass the stored state and the arriving
ticket separately to `resolve`. Replay its actions even when the next
state is zero. A successful map still requires one unmap if the frame
was superseded. A rejected map acquired nothing.

A positive even state is ready. An odd state is pending. Zero retires the
reader. A crossed or duplicate reply preserves state and emits no action.
Tickets are local to a reader. The host must pair the reply with its
original buffer and keep that buffer alive through resolution.

The pure functions `begin` and `complete` specify the transitions. The
effectful wrappers log operations generated from WebIDL. See the compact
NTT explorer and Orbit for two consumers with different acceptance rules.

## Compute passes

`compute` records one pipeline selection, a data group, a fault group,
a one-dimensional dispatch and an end marker. Group slots are local to
the pass. Each caller validates its own pipeline index and extent before
recording. Orbit projects the data group from a frame arena. The NTT
explorer selects it from the current transform step.
