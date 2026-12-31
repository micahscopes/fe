# A reader needs one operation

```fe
pub fn get_text<C: Send<Doc::GetText>>(_ client: mut C) -> Text
uses <C as Send<Doc::GetText>>::E
{
    client.send(Doc::GetText {})
}
```

The [document example](tests/document/src/lib.fe) has two readers. A snapshot
can answer `GetText`. An editor can also insert, save and close. Saving uses
a mutable store. Reading either document needs no store.

- The actor library re-exports `Request` and `Handles` from `core::message`.
  A request fixes the reply type. `Handles<M>` supplies the behavior and
  effects for one receiver and one request.
- A client uses `Send<M>`. `Direct<A>` calls the handler on the same actor
  and returns its reply. The client sees the handler's effects.
- `Doc::Family` lists the operations in declaration order. A reader has no
  bound on the rest of the family.

The declaration `pub mod service with (Family<Doc::Family>)` generates
one function. `service::connect(editor)` wraps the editor in `Direct` after
checking one handler bound per listed request. Adding a fifth request
requires its handler at this call. The snapshot reader still needs only
`GetText`. A repeated request type, even through an alias, is an error.

From the repository root, run `fe test ingots/actor/tests/document`.
The [tests](tests/document/src/tests.fe) use an editor through both entry
points. Closing it rejects edits and prevents writes. Its text remains
readable, and the other editor can still save.

## When the caller returns before the reply

The [mailbox](tests/mailbox/README.md) uses the same editor. Acceptance
pairs a request with its own reply port. Serving it produces a carried
answer. The queue still owes placement in the caller's slot until that
step is complete. Moving the delivery or the answer transfers the obligation.

## Publishing a counter

The [counter](tests/counter/src/lib.fe) handles six ordinary requests.
`Count::Mix` takes three `u32` values. Starting at 10, `(2, 7, 1)` yields
281. Swapping the first two inputs yields 731, so a reply test checks the
field mapping independently of the types.

The [publisher](tests/publication/src/generate.fe) chooses a Solidity
signature, access to state and a payment rule for each operation.
`fold_requests` visits the declared family in order. The [publication library](../actor_sol/src/publication.fe)
checks one entry per request and emits a wire declaration and a matching
receiver together. Both use the request's reply type. The contract
compiler connects the Fe input decoder to each named arm and emits the JSON ABI.

The receiver returns the handler's answer. The [EVM host](../std/src/evm/effects.fe)
then finishes the [writer](../std/src/abi/reply.fe) or reverts the call.
A failed reply rolls back the handler's writes. Keeping that step outside
the receiver preserves the effects the caller sees. The [echo methods](tests/publication/src/bytes.fe)
return bytes without reading state, so both appear as `pure` in the ABI.

```sh
fe test ingots/actor/tests/counter
fe test ingots/actor/tests/publication
```

One [client](tests/publication/src/tests.fe) uses the handwritten wire types
against both contracts. It checks replies, payment, truncated input and
the state after a handler writes and then fails.

The [read-only endpoint](tests/publication/src/reads.fe) selects just `Get`
and `Zero` from the same actor. Both are public ABI entries. Any caller can
read the value. Only the owner can read the marker. The endpoint passes
read access to state in either case. Even its owner cannot call `Add`.

The publication test calls this endpoint from two addresses. Its authorization
check is an ordinary Fe function that uses the caller and stored owner.
Adding a handler to the actor cannot add an entry to the declared family.
