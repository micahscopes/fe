# Fe at compile time, from a mathematical definition to a GPU program

Start with one question. Can a compiler keep four values in a lane, skip writing an intermediate buffer and give every caller the same result? The [verified IR experiment](https://github.com/fe-lang/sonatina-verification/blob/ae289d2901a1506938e2b80a93e44dbc114da61d/docs/notes/fe-scheduling.md) gives a precise answer for two layers of a 16-point transform. This guide shows where the same decision arises in Fe, how to try it, and where the two implementations still need to meet.

## Five minutes with the example

From the Fe checkout root, the first command needs just Python 3. The other two use Lean 4.35.0 and Std.

~~~sh
cd demos/shapes-const-probe
python3 compact/region_check.py
lean nested/Nested.lean
lean compact/Layer.lean
~~~

Read each output row as three sets of offsets into input A, intermediate B and output C. Lane 0 reads 0, 4, 8, 12, produces B at 0, 1, 8, 9 and owns C at 0 through 3. Aliasing A and C lets lane 0 overwrite lane 1's input at 1. The printed sets are sorted. The checker also follows ordered input and result ports internally. Swapping two inputs can preserve every address and change the answer.

The Python check covers 25 legal intervals and five negative controls. It independently reconstructs the indexing rule. It does not inspect compiled GPU instructions. The two Lean files prove conditional facts about nested minimization, arithmetic, address recovery, bounds and disjoint writes. Read their hypotheses and printed axioms.

To run the sibling experiment in [sonatina-verification](https://github.com/fe-lang/sonatina-verification/tree/ae289d2901a1506938e2b80a93e44dbc114da61d), check out the linked revision and run from that repository with its own toolchain.

~~~sh
lake build Sonatina.Checks.FeFusion
~~~

## What Fe is trying to express

A programmer defines a number-theoretic transform (NTT) over a finite field. Output k is the sum of input j times ω raised to j·k, for a root ω of exact order N. A two-point butterfly returns a sum and a difference. On a composition of shapes, transform one coordinate, multiply by the phase relating the coordinates, then transform the other. Reassociating pairs changes where those phases appear. Left nesting, right nesting and a balanced bush all have to yield the same ordered coefficients.

[Structure](../../ingots/structure/src/) gives the containers, field operations, transform and scan. [The circuit](../../ingots/structure/src/circuit.fe) lets small executions expose their wires. [Compact layers](compact/README.md) represent the regular binary graph with one descriptor per layer. Sixteen descriptors describe 524,288 butterflies at 65,536 points. Choosing which layers run together is a second decision. A balanced tree need not imply a particular fusion depth.

### Three different jobs for the language

| Job | Mechanism | What to inspect |
|---|---|---|
| Express the family | Higher-kinded shape parameters, trait families and associated types connect a container, its positions and the arithmetic provider. | [Shape definitions](../../ingots/structure/src/shapes.fe) and [the transform](../../ingots/structure/src/fft.fe) |
| Choose an implementation | Compile-time function evaluation (CTFE) runs bounded ordinary Fe over descriptors and costs. A closed provider supplies alternatives through a trait. Scalar const arguments select concrete implementations. | [Planner](../../ingots/parallel_plan/src/lib.fe) and [nested clients](nested/src/lib.fe) |
| Emit the selected program | Typed quotation and generated declarations produce specialized entry points. The compiler still checks names, types, visibility and effect requirements. | [Generated stage family](compact/src/lib.fe), [module tests](../../crates/fe/tests/generated_modules_cli.rs) and [derive interface](../../ingots/core/src/derive.fe) |

The integrated compiler includes type functions, written derive, quotation lists, generated declarations and checks on reliance on unsafe implementations. These have distinct clients. The scheduler currently uses closed providers and bounded tables. Generic captured callbacks over the original shape traversal remain a compiler test case. The compact binary derivation is a second implementation checked against small wires. An eventual generic interpretation must preserve those checks.

The native and Wasm routes use Sonatina. The [GPU lowerer](../../crates/gpu/src/lower.rs) consumes normalized Fe bodies directly and builds dedicated GPU IR. Naga participates in shader generation. The verified IR experiment is an independent model. A proof there currently says nothing by itself about the GPU compiler's output.

## Why a child must sometimes keep several answers

In Synthesis 3, [minimum](../../ingots/parallel_plan/src/lib.fe) visits each alternative once. Its callback returns a complete candidate. A strict comparison keeps the first witness on a tie. Each use supplies an infeasible initial candidate. Only compare candidates that meet the same external contract. The parent sets the budget before the child ranks providers, since the cheapest provider in isolation can exceed the parent's live storage.

The browser uses the same function to select a common layout. Each layout carries both plans, one with a private intermediate and one with a visible snapshot. The winning plans feed dispatch directly. Missing measurements are excluded, while a valid computed cost of zero can win. The conditional Lean theorem in [Nested.lean](nested/Nested.lean) allows the number of child operations to depend on the cut and excludes zero-footprint providers. It assumes local and outer minimization and arithmetic without overflow.

[The nested client](nested/src/lib.fe) offers two ways to compute a widening product. A parent gives the child a per-value allowance derived from its live width. With 80 words a depth-four transform fits the five-word implementation. With 96 it can select the six-word implementation. The scores are synthetic. Ordered scan reuses this interface and changes the number of live values and products. Composing 2x+1 then 3x+1 gives 6x+4. Reversing them gives 6x+3. A sum-only test would miss the error. Check both every exclusive prefix and the final total.

### Two computations sharing a storage budget

Suppose a 16-point transform and an ordered affine scan must both fit. Each offers three cuts and two arithmetic providers. For a given transform choice, the scan can spend at most the remaining words. The parent visits each transform offer with `region_at` and calls the scan planner with that allowance. `together_in` keeps the least total work and returns both executable choices. Ties keep the first pair in transform-major order. Zero storage marks an unavailable plan. The formulas assume representable work and footprints, independent children and a common external layout. Any cross-child conversion cost or shared scratch space would need its own accounting.

At 116 words the cheapest transform spends 96, leaving a 20-word scan and costing 404 work units together. The joint minimum spends 24 and 48 words and costs 276 units. Both select depth two and the parallel product. These units model work. They do not predict elapsed time or establish physical GPU residency.

The Fe test `resident_choices` compares both witnesses with all 36 pairs at every budget from 0 through 289. It executes the compile-time selection on the transform basis and ordered scan prefixes. [Nested.residual](nested/Nested.lean) proves that replacing the right menu by an optimal response preserves feasibility at every work limit. Its hypothesis requires a feasible minimum whenever a feasible right choice exists. The theorem concerns the mathematical search rule. Fe execution is checked separately.

### Regrouping a third computation

`Resident` exposes a storage and work offer plus an absent witness. Both `Plan` and `Joint<L, R>` implement it. A parent can use either as a child and still reach every selected provider and cut. For example, `TRIPLE.right.left.variant` selects the scan's multiplication provider at compile time.

The three independent requests are a transform, an affine scan and a batch inversion. To group the first two, `pair_in` forms every feasible pair before asking the inversion planner what fits. To group the last two, the transform instead asks a nested `together_in` for the best scan and inversion in the remaining space. Committing to the locally cheapest first pair would lose options. The two searches preserve the same left-to-right menu order on ties.

[Nested.regroup](nested/Nested.lean) proves that each fixed triple has identical feasibility, storage and work under either grouping for any budget. It assumes exact arithmetic. The Fe tests additionally check which concrete provider wins.

At 70 words, the transform takes 20 words with the serial product at depth two. The scan takes 24 with the parallel product at depth one. Inversion takes 24 with the parallel product at depth two. The test executes these choices on native and compares both searches with 216 triples at each budget from 0 to 385. A separate tied menu checks that equal cost preserves the first feasible witness even when another leaves more space. These tests concern independent work with additive footprints. They make no assumption that a GPU actually runs the three jobs concurrently.

### Keep alternatives across representation boundaries

[Polynomial multiplication](compact/src/lib.fe) makes the general problem visible. Two forward transforms feed a pointwise product and an inverse. A mixed representation costs 13 before the remaining work, versus 17 for two Montgomery outputs. Under one profile the totals become 24 versus 20. Dropping the second alternative early loses the optimum. This is a synthetic example of a real interface requirement.

The CTFE planner pairs two typed spectra with `pair_in`. Both 16-word spectra must fit. This footprint models the input spectra alone. The `by_exit` function retains a cheapest witness in each output representation. The inverse transform then prices each retained result. This is sound when the continuation can observe only the exit class, as formalized in [Nested.byExit](nested/Nested.lean). If a later operation also observes a layout or a lifetime, include that difference in the class before minimizing. Equal prices retain the first witness.

The original cost table and flat enumeration serve as independent checks. The generated kernels now consume the typed selection. The letters in `poly_cc`, `poly_mc`, `poly_cm` and `poly_mm` give the left and right forward representations in order. A canonical pair needs one recoding before the pointwise Montgomery multiply. A mixed pair produces canonical words. Two Montgomery inputs produce Montgomery words. All four inverse paths return the same coefficients.

Run the GPU integration test `compact_ntt_products` in `fe-gpu` with `FE_GPU_OUT_DIR` set to capture the four shaders. In a WebGPU browser load [check-products.js](compact/check-products.js) and call `await checkProducts(shaders, null, 20)` with a dictionary mapping each kernel name to WGSL text. This checks 65 independent 16-point cyclic products against direct BigInt sums and a guard word. One warm-up precedes 20 measured rounds in alternating order. The results separate GPU timestamps in nanoseconds from submission and readback in milliseconds. Passing zero rounds runs correctness checks without timestamp queries.

The proposed handoff retains a candidate for each externally distinguishable boundary. Record ordered ports, encoding, placement, observations, permissions, remaining launch conditions, cost and a recipe pointing to the chosen children. Compare costs only after establishing legality. Keep the recipe through specialization so a checker can compare the chosen program to the emitted one. The existing uniform cuts, interval search and representation joins still use different selection code.

## Run the Fe clients

From the Fe repository root with its build prerequisites installed, use the same checkout for the compiler and examples. The last command needs a compatible GPU adapter or software Vulkan.

~~~sh
cargo build --locked -p fe
target/debug/fe test --backend native -O 0 ingots/parallel_plan
target/debug/fe test --backend native -O 0 demos/shapes-const-probe/nested
target/debug/fe test --backend native -O 0 demos/shapes-const-probe/compact
cargo test --locked --profile test-release -p fe-gpu --test shapes_matrix nested_products -- --nocapture
~~~

If Cargo uses a custom target directory, substitute its debug path. With the Synthesis 3 compiler at f12fe425a6, 11 planner tests, eight nested tests and 36 compact tests passed. The nested tests compare both planners with six joint alternatives at each budget from 0 through 193. The GPU test passed on llvmpipe. It checks specialized arithmetic and transform answers. Its nested entry calls the shape transform directly, so it cannot attest that the selected cut ran. The compact client separately exercises generated GPU stages. Treat physical timings, correctness and schedule identity as separate results.

## First joint experiment

1. **Fe compiler.** Export one specialized pair of layers with ordered producer and consumer ports, actual operations, physical ranges, visible outputs and source identity. Preserve both original and candidate recipes. Begin with the four rows above.
2. **Verified IR.** Replay that export against [FeFusion](https://github.com/fe-lang/sonatina-verification/blob/ae289d2901a1506938e2b80a93e44dbc114da61d/Sonatina/Checks/FeFusion.lean). Return the first conflicting address, operand or observer on rejection. Separate static facts from obligations such as actual buffer disjointness at launch.
3. **Planner.** Test boundary prices 2, 3 and 4 against costs 6 + price and 9. Expect two passes, two passes on a tie, then fusion. No price can authorize deleting a promised publication. Add a third candidate that forwards B locally while still publishing B for another reader.
4. **Backend and runtime.** Check the emitted entry and actual dispatch sequence against the recipe. Mutate a port, alias the buffers and add a reader of B[0] separately. Keep faults, partial overlaps, barriers, visibility and lifetimes explicit. The current pure model assumes total butterflies and a snapshot reference.

[WritePair](compact/verification/README.md) is a separate Lean 4.29 client of the earlier heap machine. It checks commuting distinct stores under subsequent computation and observation of any one cell. [The exported arithmetic check](nested/proof/Check.lean) uses the separate Fe semantics test library and is differential testing. Neither is a proof of a compiled kernel.

## Other clients and why they matter

- [Web IDL](../../examples/ctfe-lexer/src/webidl.fe) exercises parsing at compile time and declaration generation from an external vocabulary. [Its CLI test](../../crates/fe/tests/generated_webidl_cli.rs) is the place to look for generated API behavior.
- [Orbit](../orbit/) exercises camera state, frame decisions and presentation. The intended actor interface must bind shader access rights, launch dimensions and completion to a request. A graph viewer should display the actual dispatch record. Full generated delivery remains open.
- On the companion branch, read `demos/sphincs/README.md` and `demos/shapes/proofs/Composition.lean`. The Keccak permutation exposes 64-bit lane representation and independent batches. The fixed public signature vector exercises dependency chains. This is a demonstration with public inputs. Reusing the new planner there is future work.

## Revision map

The first branch suffices for the transform work. The second is an independent checkout. Do not stack these branches or merge the verification repository into the compiler.

| Repository | Snapshot | Purpose |
|---|---|---|
| Fe | `local/share-ctfe-scheduling`, implementation `123fab27f46b74da62d93fbebbdbb9b847979161` | Integrated compiler, planner, GPU clients and Lean files. The guide is in a following documentation commit. |
| Fe | `local/share-ctfe-applications`, `d35bf0fb485381368d572be74f93e9b8bd051432` | Permutation, signature and shape-law experiments |
| Fe | `d972c3be0155af4714d84c7f3e498afcea5c704c` | Included synthesis baseline with written-site trust. Integration landmarks include trait families 224630d20f, derive cc651aebf0, GPU b93e30855f and generated declarations plus Web IDL 60f9943ac7. |
| [Sonatina](https://github.com/fe-lang/sonatina/tree/8b8ffd875a9d3aaac0e0fea55c3e5389d65b642f) | `8b8ffd875a9d3aaac0e0fea55c3e5389d65b642f` | Cargo lockfile dependency |
| [Sonatina verification](https://github.com/fe-lang/sonatina-verification/tree/ae289d2901a1506938e2b80a93e44dbc114da61d) | `ae289d2901a1506938e2b80a93e44dbc114da61d` | Four-lane experiment. The older WritePair client pins its own revision. |

The Fe branch labels above are local preparation names. Use the distributed refs for checkout and verify the implementation commits. No separate compiler patch stack is required.

## From a shape to local values

In [compact/src/lib.fe](compact/src/lib.fe), start at `register_law`.
The equation is `same(register_transforms::bush(x,powers), dft(x,root))`.
The same law applies to the left and right trees. All use the same input
and natural frequency order. The test exercises all 16 unit vectors and
a ramp. It assumes the powers come from the specified primitive root.

In `RegisterTransforms`, the call `register_entry<Bush<2>>(ident_of(b"bush"))`
supplies the shape and exported name. A `Pair` contributes one stage,
`Par1` contributes zero and composition adds stage counts. Hence
`Bush<2>` has four stages and sixteen positions. The compiler checks
`S::SIZE == 1 << D` before generating the layers. See `stage_count_law`
in the structure tests for an example up to `Bush<4>` (65,536 positions).

The same generator accepts `RPow<Pair,3>`. The test `register_eight_law`
checks all eight unit vectors and a ramp. The shape supplies the phases and destinations
through [`structure::stage::butterfly`](../../ingots/structure/src/stage.fe).
The two operands of pair k are k and k + N/2. The same record supplies
both phase exponents and both destinations to the CPU evaluator, the
register generator and [the interactive view](compact/src/graph_view.fe).
The view computes only the selected node. It obtains physical placement
separately from the selected launch plan.

With a Wasm build and the JSON returned by `tracePreview`, run
`node compact/check-launch.mjs MODULE.wasm TRACE.json --exhaustive`.
It checks rendered labels and follows both output edges at three
positions in every layer. It also checks all 19 exported fields at
each position against independently reconstructed trees and the
recorded dispatches. This compares logical wiring and dispatch
metadata. It cannot inspect the instructions executed inside a GPU lane.

`register_pair` omits unit weights and invokes the ordinary Fe pair FFT.
`register_body` binds each pair once and names its two destinations
in a CTFE table of projections. The generated sixteen-point body contains no loop
over stages or pairs. The input conversion and power table are separate.

The four-value digit used inside the 65,536-point GPU program has the
same generator. `core::meta::bind_locals` supplies one fresh variable
per butterfly in a single callback, even when all labels are identical.
The pair count defaults to `N/2`. Its two conditions, `Pairs > 0` and
`2*Pairs == N`, require a nonempty layer with exactly two slots per
butterfly. The first condition also satisfies the binder's requirement.
The output is an ordered list of expressions, spliced into an array
with `quote stmts { return [${..result}] }`. A request for the first
layer appends its references after the final values. The GPU test checks that no temporary arrays remain in the
sixteen-point body. See [the depth reduction](reductions/README.md).

Run the native suite with `fe test --backend native demos/shapes-const-probe/compact`.
The `register_grid` test in `crates/gpu/tests/shapes_matrix.rs` checks
the sixteen-point bush on the interpreter and software Vulkan against
a Rust direct sum using 128-bit arithmetic. One invocation computes a
whole small transform. This is a correspondence test. The larger GPU
program distributes four-value digits across cooperating invocations.
