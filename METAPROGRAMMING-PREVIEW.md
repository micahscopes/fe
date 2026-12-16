# Metaprogramming preview v4

[Start with the leanSPHINCS replay](demos/sphincs/PREVIEW.md).
The common question is which observations a generated implementation
must preserve. For a chain that includes the absolute step and its label.
For a transform it includes the ordered spectrum and any requested
intermediate value. A compiler can specialize code after the Fe program
has made those choices explicit.

## Read the implementation

| Layer | Source | Example of the boundary |
|---|---|---|
| Generated Fe items and quotations | [Core representation](crates/hir/src/core/meta.rs), [array splice tests](crates/parser/tests/quote_list_splice.rs), [Classic](crates/fe/tests/fixtures/classic_generation/) | Generate declarations, bind scoped locals and splice a computed list of expressions. |
| Compile-time search | [Planner](ingots/parallel_plan/README.md), [Keccak](demos/sphincs/fe/permutation/src/lib.fe) | A parent prices alternatives with their observation costs. An inner generator specializes indices while the outer plan selects cuts. |
| Trust and access | [Semantic checks](crates/hir/src/analysis/semantic/access/trust.rs), [derive tests](crates/driver/tests/derive_provider_trust.rs) | A provider's declared dependencies matter when code runs during compilation. |
| Requests, dispatch and browser calls | [Request](ingots/core/src/actor.fe), [actors](ingots/actor/src/lib.fe), [Web IDL](demos/webidl-catalog/README.md) | Keep the request and reply relation separate from issuing a device command or taking custody of its result. |
| Downstream applications | [SSZ](examples/ssz/README.md), [transform](demos/shapes-const-probe/compact/README.md), [Orbit](demos/orbit/perturb/sonatina/README.md) | Alternative placements must agree on the output, including checked failures and the lifetime of intermediate values. |

## Integration boundary

This branch descends from the scheduling share and the checked Synthesis
3 snapshot at `1e6314b45a`. It incorporates upstream Fe through
`bf66f1c87a`, including borrowed ABI fields and call-site associated
function lookup. Cargo pins Sonatina `6fa8987147`. The legacy Fe GPU
test backend remains available for reproducing the leanSPHINCS examples.
The experimental Sonatina shader emitter used for Orbit is separate
from that dependency. It is unnecessary for the signature replay.

The applications share at `d35bf0fb48` was a sibling history. The
selection, tree, opening and browser controls are included here alongside
the newer generated permutation, chain kernels and checkpoint plans.
Use this checkout alone for the native examples.

This is an integration preview, with written-site trust and the existing
family implementation. Later experiments in candidate accounting and
projected family defaults overlap the compiler's lookup, inference and
generated-item paths. They require separate reconciliation and tests
before adoption. The experimental frame proposal backend also has its
own Sonatina dependency. This branch makes no claim of full workspace
validation, verified code generation or a complete Fe signature system.

## Known integration risks

The preceding combined workspace run exposed collisions between the
actor prelude's `Request` and a record of the same name, changed actor
snapshots, six trust diagnostics and a language-server notification
ordering failure. Treat those as open until retested. The preview includes
the typed Web IDL discovery correction and parser tests for array element
splices. The grammar still rejects a splice in a repeat expression.
For actor clients prefer qualified paths such as `core::actor::Request`.
Keep generated code and providers under review when trying this branch.
