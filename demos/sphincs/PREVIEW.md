# Fe metaprogramming preview v4 for leanSPHINCS

Start with [the permutation](fe/permutation/src/lib.fe). One round takes a
5 × 5 grid of 64-bit lanes to the next grid. Read the ordinary operations
and then `Round`, which builds the specialized Fe item. Both versions see
the same round input. The test compares every lane after every round.

Now follow one [labelled chain](fe/chains/src/lib.fe). Choose a cut at
step 7 of 15. Run seven steps, retain the digest, then resume at **7** with
the same public seed, layer, tree, keypair and chain index. The result must
equal one uninterrupted run. Resuming with the same digest at step zero
applies different labels. This is why the absolute index appears in the
[Lean statement](Checkpoints.lean).

## Try it

From the checkout root, use the repository Rust toolchain, Python 3 and
Lean 4.35.0 with its standard library. The first command builds Fe with
native and Wasm support and exercises seven ingots. Set FE to an absolute
path to reuse a compiler built from this branch.

```sh
NATIVE_ONLY=1 bash demos/sphincs/check/preview.sh
```

For the full replay add Node.js 22, a Vulkan loader and Mesa's llvmpipe
Vulkan driver. The test selects llvmpipe by name. A hardware adapter
alone will not satisfy that check. The driver library must be visible to
the test process. The optional checkout provides the exact public bytes
from [the upstream test](https://github.com/ethereum/lean-sphincs/blob/a6d1db60a25539857124079b45ddc0c08d9fca65/evm/test/LeanSphincs.t.sol).
It must contain that commit. No working tree changes are needed there.

```sh
LEAN_SPHINCS=/path/to/lean-sphincs bash demos/sphincs/check/preview.sh
```

The script prints the output directory. Without LEAN_SPHINCS the Rust
fixture still checks the length, counters and SHA3 digest. With it, the
fixture also checks each of the 5,646 bytes. The CPU fixture assembles the
signature. The GPU tests separately compare Fe outputs to Rust, including
inactive padding and fault cases. Use only the public fixture for these
experiments.

## What the checks establish

| Question | Where to look | What gets checked |
|---|---|---|
| Can the chain be split? | [Checkpoints](Checkpoints.lean) | An arbitrary indexed step composes at the correct offset. Retaining an observation and splitting the run agree under the stated hypotheses. |
| Which splits are legal? | [Compile-time search](../../ingots/parallel_plan/src/frontier.fe) | For each requested interior step, Fe selects two boundaries. The script generates fourteen Lean theorems from the exported Fe plan. Each checks publication, nonempty pieces and the smallest achievable longest piece for that request. |
| Which success counts first? | [Selection](fe/selection/src/lib.fe) | Structural scans preserve ordinal priority, including a bush. Earlier unresolved attempts block publication. |
| What does a tree address mean? | [Tree](fe/tree/src/lib.fe) and [opening](fe/opening/src/lib.fe) | Height and position determine the ordered children. Reconstruct the root with the labelled hash and check all eight leaves of the example. |
| Where does data move? | [GPU integration](../../crates/gpu/tests/sphincs_permutation.rs) | Each pass has a checked layout. Chain and permutation checkpoints are compared with independent prefix results. |
| What remains to prove? | [Arithmetic model](../shapes-const-probe/compact/Truncate.lean) | The arithmetic identities cover integer narrowing. Only the abstract scheduling laws and generated plan properties above are proved. Compiler correctness, the full cryptographic construction and its security remain outside these proofs. |

A useful next proof is to instantiate the indexed step with the upstream
digest and address functions, prove agreement of the packed Fe label with
the external byte layout, then use the append lemma for each exported
cut. Keep the byte-level premise explicit. A matching final digest on a
single fixture cannot establish it for all inputs.

## Optional browser comparison

The [browser harness](check/keygen-probe.sh) builds Rust/Wasm from the
public test and uses JavaScript Promise Integration to call WebGPU. It
requires the wasm32-unknown-unknown Rust standard library, wasm-ld,
wasm-opt, and a browser with JSPI, hardware WebGPU and timestamp queries.
Use the output directory of the full replay with the external fixture.

```sh
bash demos/sphincs/check/keygen-probe.sh "$out/top.wgsl" > "$out/key.js"
bash demos/sphincs/check/keygen-probe.sh "$out/lower.wgsl" "$out/public.sig" > "$out/sign.js"
```

Each file evaluates to an async function. Invoke it on a secure page.
The key experiment moves the top chains to the GPU. The signing experiment
moves the two lower trees' 2,304 chains to the GPU. Rust/Wasm retains
the remaining work. Each runs seven CPU, hybrid, hybrid, CPU quartets.
The timer excludes compilation and final comparisons. The signer checks
all public signature bytes on each repetition. The harness rewrites a
specific Rust fixture and is coupled to its source layout. This is a
comparison against the same Rust/Wasm fixture on the CPU. It provides
neither a standalone Fe signer nor a production signer comparison.

See [measurements and protocol](README.md) and the
[branch integration notes](../../METAPROGRAMMING-PREVIEW.md).
