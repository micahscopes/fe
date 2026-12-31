# Compare actor calls on a local EVM

The same counter can be exposed through a handwritten contract, generated
receiver arms, or two ordinary entry functions. Send each version the
same bytes and inspect its replies, storage, balance and public interface.

Use a matching `fe` binary, Node.js 22 and the Foundry commands `anvil` and
`cast`. Run from the repository root. Each script starts its own local
Cancun chain and stops it after the checks.

```sh
out=$(mktemp -d)
tests=tests/evm_input/publication
emit=bytecode,runtime-bytecode,abi,metadata

fe build --backend sonatina -O 2 --emit "$emit" --out-dir "$out/calls" ingots/actor/tests/publication
node "$tests/actors.mjs" "$out/calls" --functions

fe build --backend sonatina -O 2 --emit "$emit" --out-dir "$out/install" ingots/actor_sol/tests/installation
node "$tests/installation.mjs" "$out/install"

fe build --backend sonatina -O 2 --emit "$emit" --out-dir "$out/echo" ingots/actor_sol/tests/echo
node "$tests/fixed_bytes.mjs" "$out/echo"

fe build --backend sonatina -O 2 --emit bytecode,runtime-bytecode,abi --out-dir "$out/reader" "$tests/static_reader.fe"
node "$tests/static.mjs" "$out/reader" "$out/calls"
```

The [counter checks](actors.mjs) send independently chosen selectors and
arguments. With an initial value of 10, `mix(2, 7, 1)` must store 281.
The tests also compare the three byte-returning examples, distinguish an
unknown method from a malformed request, and call the restricted endpoint
as its owner and as a guest.

The [installation checks](installation.mjs) change the order of two
same-typed arguments and read both fields back. They try a deployment
that lacks only a trailing zero byte. Both the named contract and the
ordinary entry functions must refuse it.

The [fixed-byte check](fixed_bytes.mjs) calls a single published method.
It compares the result against an independently encoded 64-byte payload.

The [static caller](static_reader.fe) reads around an attempted write.
The write must fail under a static call. A regular transaction making
the same request must succeed. The second static read must see 281.
