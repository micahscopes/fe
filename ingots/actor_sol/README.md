# Publishing a set of requests

A counter can answer three requests. A reader should expose just one.

```fe
pub type Methods = (Add, AddBytes, Get)
pub mod api with (SolEndpoint<Counter, Methods>)
pub mod reader with (SolEndpoint<Counter, (Get,)>)
```

Each [module](src/lib.fe) generates an `enter` function. It reads the
selector once and decodes only the selected request. The receiver provides
the handler. The caller supplies a consuming byte sink for the reply.
A missing handler, missing decoder, repeated request or repeated selector
is a compile error.

`enter` takes ownership of one input. A byte source can implement
`ByteSeq` and `Droppable` without implementing `Copy`. Each decoder borrows
the same cursor. For a custom [decoder](../abi/src/layout.fe), read only
the field identified by its `SolSpan`.

The [tests](src/tests.fe) submit a valid write to the reader.
The selector is unknown at this endpoint and the counter stays at 10.
A short argument to a published operation is malformed. Only an unknown
selector can use the example's fallback. Both failures abort the sink.

A local encoding error after the handler runs leaves its state changes
in place. A contract can instead revert the call, as the
[record example](../../tests/evm_input/wide) does.

## Publish one operation without a contract

The [echo example](tests/echo/src/lib.fe) defines a request and a handler
with no stored state. Publishing it takes one method description.

```fe
stateless(
    ident_of("FixedEcho"),
    (Echo,),
    Mirror,
    [pure(Echo, "Echo", "echo(bytes1,bytes32)")],
)
```

Inside `Generate::generate`, this returns the complete module contents.
Each call starts with a fresh `Mirror {}`. Its only method returns both
fields in order. The generated interface has no constructor arguments
or fallback. The library emits a wire `msg` and two entry functions.
Build the [package](tests/echo/fe.toml) with `fe build --emit abi` to
inspect the single public method in `FixedEcho.abi.json`.

## Give an actor deployment arguments

The [installation example](tests/installation/src/lib.fe) takes two
`u32` fields in declaration order. A single choice supplies the argument
type and payment rule to both the constructor and its public description.

```fe
let start = constructor(Seed, quote { initialize }, payable: true)
let entry = endpoint(
    object,
    functions,
    initialize: Option::Some(start),
    fallback: Option::None,
)
```

Here `initialize` takes one owned `Seed`. The generated installer reads
the arguments after the runtime image, checks the input bounds and
calls the function once. A payment at deployment grants no write access
to the two read methods. For a nonpayable initializer with no arguments
use `setup(quote { initialize() })`. Use `Option::None` to publish no
constructor.

The example includes an ordinary contract as a reference. Compare the
interfaces with `fe build --emit abi ingots/actor_sol/tests/installation`
from the repository root. `PaidSeed` and `DeclaredSeed` agree. Only the
constructor payment rule changes in `FreeSeed`.

## Which operations appear in a contract?

The [read-only endpoint](../actor/tests/publication/src/reads.fe) selects
two operations from a counter that implements six. The owner can call both.
A guest can only call `Get`. Even the owner cannot use this endpoint to write.

```fe
let state = read("state", quote type { State })
let restricted = [state, read("owner", quote type { Owner }), read("ctx", quote type { Ctx })]
let get = expose(Count::Get, "Get", "get()", [state])
let zero = expose(Count::Zero, "Zero", "zero()", restricted)
let (methods, arms) = publish(Reads, wire, target, [get, require(zero, allowed)])
```

[`publish`](src/publication.fe) takes the ordered request family, the name
of the wire interface, the receiver expression and one entry per request.
The family chooses which operations exist on the endpoint. Each entry
specifies a wire name, signature and the effects needed by the handler and
its caller check. `require` adds that check. Use `payable(get)` to accept
value without granting a write.

The two results splice into a `msg` and a `recv`. Both get their reply
types from the requests. The contract supplies storage and initialization.

The [counter](../actor/tests/publication/src/generate.fe) also uses
`project` to generate ordinary functions for the same requests. A grant
such as `write("state", quote type { State })` supplies the field in the
receiver, the typed effect in the function and the public method label.
The function checks the guard and handler with that grant, even when
the dispatcher can access more state. An endpoint that supplies the
storage must run the generated call once and return its answer.

Pass the functions from `project` to `endpoint` to share the installation
and dispatch code. The optional initializer and fallback each take no
arguments, reject payment and return unit. A short or unknown selector
runs the fallback if present. An invalid argument to a recognized method
always aborts.

## How many bytes belong to the reply?

Use `encode_reply(value)` when the handler has already produced
its answer. The buffer reserves exactly the number of bytes in a Solidity
return list. A single dynamic value needs a leading offset. A tuple is
already the list, so its first field starts at byte zero.

The [byte test](src/tests.fe) returns two bytes. Its three words hold
the offset 32, the length 2 and the padded data. The byte dispatcher uses
the [Solidity encoder](../abi/src/layout.fe). A [named contract](../actor/tests/publication/src/bytes.fe)
returns a typed answer to its host. Both finish the same kind of
[bounded writer](../std/src/abi/reply.fe). Use `encode_sol_to` for a bare
payload such as the 20-field record.

Run `fe test --backend sonatina ingots/actor_sol` from the repository root.
