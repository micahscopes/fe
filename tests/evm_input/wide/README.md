# Returning a record through a carried writer

The [handler](src/lib.fe#L173-L183) returns the record it receives. Both
[entry points](src/lib.fe#L194-L228) size the reply and give the encoder a
[writer](src/reply.fe#L5-L54) that owns a single allocation.

Each successful write returns the next writer. A failed write aborts it.
Finishing opens the writer and checks its final length. Fe checks the
ownership of the writer. The offset of each byte and the width of each
write still come from the implementation.

The [small example](src/reply.fe#L56-L100) writes a two-byte prefix and
a 32-byte word at offset two. A capacity of 34 bytes gives an exact fit.
A capacity of 35 leaves a byte unwritten and fails at finish.

Run these commands from the repository root with a compiler built from
this checkout.

```sh
fe check tests/evm_input/wide
fe test --backend sonatina --jobs 1 --filter reply_buffer tests/evm_input/wide/src/reply.fe
```

The second command exercises the writer in isolation. The [mailbox
example](../../../ingots/actor/tests/mailbox/README.md) uses the same
ownership rule to keep track of pending replies.
