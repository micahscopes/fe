# How do two saves get different answers?

The [document](../document/src/lib.fe) can be saved only while open.
The [test](src/tests.fe) posts a save, a close and another save before
the looper does any work. Both saves have the same type. Only the first
one writes. Reading the second answer first checks that replies follow
the caller.

```fe
let a = admitted(queue.post(Doc::Save {}))
let close = admitted(queue.post(Doc::Close {}))
let b = admitted(queue.post(Doc::Save {}))
var replies = with (store) { queue.drain(mut editor) }
assert(!replies.take(b).written)
let Closed {} = replies.take(close)
assert(replies.take(a).written)
```

The [looper](src/mail.fe) accepts three posts and returns a fourth
message unconsumed. Every accepted request travels with its own reply
port. Draining serves each delivery once in posting order. The handler
is the same one used for a direct call.

A batch supplies an abstract type `B` to `run`. A `Ticket<B, M>` can
retrieve only the reply to `M` in that batch. Passing a ticket between
two batches is a type error. The slot within a batch is still the
runtime's responsibility. Reversing the save destinations inside
`accept` must fail the test even though each port is consumed once.

The looper can also hand a delivery to a closure. In the [one-shot
example](src/mail.fe), a generic function calls it with a mutable editor.

```fe
let close = |target: mut Editor| delivery.serve(mut target)
let answer = apply(mut editor, close)
replies.put(answer)
```

Skipping the call loses the delivery. Calling twice reuses a moved
closure. Even after the call, discarding the answer loses the pending
reply. The compiler rejects all three edits.

This example requires a compiler with `carry`. From the repository root
run `fe test ingots/actor/tests/mailbox`. The example drains a local
queue to completion. It does not model cancellation or transport failure.
