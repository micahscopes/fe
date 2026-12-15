# A public leanSPHINCS vector on WebGPU

What can we evaluate together without changing the signature? Start with a
single fixed permutation on a five-by-five grid of 64-bit lanes. Give it a
collection of independent inputs. For every position i, decoding output i
must give the permutation of input i, regardless of neighbours, batch size
or workgroup boundaries. The Fe program in [permutation](fe/permutation/src/lib.fe)
uses the same 24 rounds for Wasm and GPU. Its storage convention represents a
lane as lo + 2³² hi and numbers (x,y) by x + 5y. The independent test uses
native 64-bit rotations.

The [test client](../../crates/gpu/tests/sphincs_permutation/vector.rs)
implements one fixed, public known-answer example from ethereum/lean-sphincs
at a6d1db60a25539857124079b45ddc0c08d9fca65. See formal/Scheme/Spec.lean
and test_python_key0_0 in evm/test/LeanSphincs.t.sol at that revision.
The profile has 18-byte hashes, 16 FORS trees and 36 chains per WOTS+C key.
The expected signature is used only for comparison. This demonstration
accepts no user keys. It gives no assurance about production signing or
side channels.

## Where parallelism comes from

| Independent inputs at a step | Why the next step waits | Permutations | Batches |
|---|---|---:|---:|
| 16 × 1,024 FORS leaves | Ordered pairs become parents | 16,384 | 1 |
| All FORS parents at each height | The hash includes height and position | 16,368 | 10 |
| 2 × 32 × 36 chains | Each chain uses the preceding digest | 34,560 | 15 |
| Parents of the two lower trees | Each level consumes the previous level | 62 | 5 |
| Total | | 67,374 | 31 |

Both lower public-key trees depend on the selected addresses. Their roots
can be computed before the messages for those layers are signed. Within a
tree, the labels and the left/right order matter. Reassociating hashes would
change the root. Keep one SHAKE stream per address, including across a rate
boundary. Taking 18-byte chunks from that stream differs from starting one
stream per chunk.

The Rust fixture coordinates these batches and supplies the serial sponge,
top-tree key generation, searches, WOTS signing, public-key compression,
path extraction and serialization. Browser mode uses the actual Fe-generated
WGSL output to build each next level. Each returned lane is also checked
against a CPU oracle. The [browser transport](check/browser.mjs) only moves
public test data, dispatches work and checks device status. It reads every
batch back. These are correctness checks, with no hardware speed claim.

## Same order, different shapes

[Selection](fe/selection/src/lib.fe) uses the same structure library as the
NTT. Take the first present result, with absence as identity. Regrouping
preserves the winner. Reordering can change it. Left and right powers of Pair
and a bush give the same exclusive prefixes and total. The standalone Fe example chooses the
first successful slot even when the example payload wraps modulo 256.
The actual fixture searches in Rust. Its randomizer wraps modulo 2^144 and
its WOTS+C counter is bounded to 32 bits. In the
Orbit example the first uncertain sample blocks a later escape. This law
applies to a window of observations that have already been computed. It
does not make the underlying orbit recurrence parallel.

## A labelled fold and an indexed chain

The [tree](fe/tree/src/lib.fe) gives a singleton its leaf value and a pair
of subtrees the value of a node at a specified height and position. The
shape fixes the grouping. At height h in a tree of height A under prefix c,
local node i has global position c × 2^(A−h) + i. Each path records the
opposite subtree's root from the leaf upwards. The testable law is that
climbing from any opened leaf gives the root of the structural fold.
For a height A tree, the fold has 2^A−1 internal nodes and A dependent
levels. The opening and climb together use the same number of nodes.

The [chain](fe/chains/src/lib.fe) uses half-open steps. Splitting [a,c)
at b gives the same result as applying [a,b) then [b,c), keeping the
original address of each step. Its test checks every cut of a 15-step chain
and three ordered node hashes against the pinned reference. The shape,
chain and selection checks exercise Fe directly on Wasm. The browser
fixture still implements its schedule independently in Rust.

## Checks

Run the Fe tests from the checkout root with a Wasm-enabled compiler.

```sh
fe test --backend wasm demos/sphincs/fe/permutation_tests
fe test --backend wasm demos/sphincs/fe/selection
fe test --backend wasm demos/sphincs/fe/tree
fe test --backend wasm demos/sphincs/fe/chains
fe test --backend wasm demos/sphincs/fe/opening
```

The fe-gpu integration test is named `sphincs_permutation`. Use the
repository build wrapper where required. Select Vulkan and the llvmpipe ICD.
The default run checks zero, three and 65 input states through GIR and
software Vulkan and reconstructs the signature with CPU batches. For
the browser run, install Chromium and Node with Playwright Core. Set
`PLAYWRIGHT_CORE` to the absolute module directory and `FE_SPHINCS_EXPORT`
to a new writable scratch WGSL path. The test writes the generated shader
there and runs all 31 batches through Chromium's SwiftShader fallback.
Set `FE_SPHINCS_VECTOR` to the decoded 5,646-byte public signature to
also compare all bytes. In either mode the signature length, the three
WOTS+C counters and the SHA3-256 fingerprint are mandatory checks.

[Opening](fe/opening/src/lib.fe) puts the two Fe definitions together.
It interprets the same tree with the labelled Keccak hash, using eight
public leaves under prefix 5. All eight paths lead to the independently
computed root. Exchanging the first two siblings invalidates every path.

### Compile-time schedule for the public key fixture

Each of 1,024 leaves has 36 labelled chains. Pointwise composition
preserves order within each chain. For any cut c, applying [a,c) and
then [c,b) equals applying [a,b). Splitting the outer map at a subtree
boundary preserves every global label. The tests in chains check both
laws and the packed implementation against direct hashing.

Fe evaluates choose_tile at compile time over complete binary subtrees.
For each feasible width w it fuses as many consecutive steps g as the
work budget permits. The cost is (1024 / w) × ceil(15 / g) dispatches.
Ties favor fewer intermediate transfers. FRAME_BYTES bounds one input
frame and PERMUTATIONS bounds work per dispatch. Both are experimental
policy inputs. They are independent of browser adapter limits.

From the repository root with a writable scratch directory in OUT run

```sh
FE_KEYGEN_EXPORT="$OUT/keygen.wgsl" cargo test -p fe-gpu --test sphincs_permutation keygen_chains -- --exact --nocapture
bash demos/sphincs/check/keygen-probe.sh "$OUT/keygen.wgsl" > "$OUT/probe.js"
```

The test reads the Fe constants through the GIR interpreter and writes
a matching .plan next to the shader. Regenerate both together. The script
requires Python, Rust wasm32-unknown-unknown, wasm-ld and wasm-opt.
Call the emitted async function in a secure browser context supporting
WebGPU timestamps and WebAssembly JSPI. Read globalThis.slabPerf for
the raw trials. The public fixture checks the seed and root after every
key generation. Rust/Wasm prepares starts, runs the plan and finishes
the tree. The Fe shader owns the full labelled chain computation.
This search applies to independent chains with a shared length.
It does not infer independence from arbitrary Fe programs.

The GPU entry packs the top-tree label and digest directly into Keccak
lanes. It shares advance with the byte-oriented chain. The GIR test compares
two chains at leaf 513 with independent Rust byte packing, checks a final
one-step interval and ensures an excess invocation leaves its slot untouched.
For a scheduling control, replacing TILE and GROUP with 128 and 15 in
this configuration should emit identical shader and plan files.

### Lower trees during signing

Set FE_SIGNING_EXPORT to "$OUT/signing.wgsl" and run the signing_chains
test in the same target. Pass the shader and decoded 5,646-byte public
fixture to keygen-probe.sh. This runs the same paired experiment with
signing timed after key generation. Each signature is checked in full.
Only the two lower trees' chain maps run on the GPU. The Rust fixture
still handles FORS, short parent reductions, search and serialization.
The header has one more word for the first tree identifier. Dropping five
low bits derives the second. The Fe planner accounts for this word.
