# Returning a record through a carried writer

The [handler](src/lib.fe#L172-L182) returns the record it receives. Two
[entry points](src/lib.fe#L190-L236) differ in how strictly they decode it.
Both reject payment and turn malformed input into a revert before creating
a writer.

The handler's reply determines the promised length. Each successful write
returns the [writer](../../../ingots/std/src/abi/reply.fe) with a longer
committed prefix. A failed write aborts it. Finishing checks the length
before exposing the buffer. Spare capacity never counts as reply bytes.

The generated `response` function returns a result to the EVM entry.
Fe checks that the writer has been consumed on each ordinary return.
Both `return_data` and `revert` end execution, so leaving a writer live
until one of those calls would miss that check.

From the repository root, with `fe` built from this checkout, run

```sh
fe check tests/evm_input/wide
fe test --backend sonatina --jobs 1 --filter reply_buffer ingots/actor_sol
```

The [writer tests](../../../ingots/actor_sol/src/reply.fe)
include a two-byte prefix followed by a 32-byte word. Finishing succeeds
with a promised length of 34. Promising 35 leaves a byte missing.
