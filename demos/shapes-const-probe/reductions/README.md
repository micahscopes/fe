# A two-price CTFE loop

The compact transform chooses among complete schedules at compile
time. These standalone files isolate the loop needed to scan prices.
They have identical inputs and expected result. Run from this directory.

```sh
fe check range.fe
fe test --backend native -O 0 range.fe
fe test --backend native -O 0 counter.fe
```

On fe-d972c3be01 the range version reports 3-0073 on the potential
destructor of Range<Known<0>, Known<2>>. It also reports 8-0062 on
start, has, next and at. The explicit counter passes and is used in
the scheduling client. This is a feature request for constant iteration
over a known finite range. Both tests should eventually return four
without permitting arbitrary non-constant iterator methods or cleanup.
The full acceptance test is compact/src/lib.fe, functions short_cover
and placement, with the equivalent range loops followed by the
compact_ntt generation and repricing test.

## Generated trait re-export

Run fe check on pending.fe and qualified.fe separately. The former
reports 19-0000 at token.tag() on the synthesis compiler f12fe425a6.
Removing the root re-export leaves discovery::GPU available and the
second file checks successfully. Replacing the trait implementation
with an inherent method also passed with the re-export in place.
These controls isolate extension method selection while the generated
trait is still opaque. Accepting it unconditionally could change which
method is selected. See the glob extension case in the driver test
generated_module_selection.rs. The compact device bridge uses the
module-qualified form.

The range and counter controls still diverge on f12fe425a6. The new
acceptance site is compact/src/lib.fe in snapshot_frontier. The range
form needs constant start, has, next and at for the finite index loops.
Its full test must preserve every physical launch in the 36-row menu.

## Scoped locals and CTFE depth

Run `fe test --backend native nested_bindings.fe`. On f12fe425a6 a
chain of 32 hygienic locals reaches 19-0000 at bind_local. Replacing
both occurrences of 32 in the test and generator with 16 passes. The
same experiment at 24 already reaches the limit. No GPU code is needed
to reproduce this result.

The real client has 32 butterflies at size 16. Earlier code nested
the continuation of each butterfly. The current core::meta::bind_locals
opens a group with a loop and closes it in reverse order. The Fe client
composes four layers of eight bindings under the same depth budget.
The scoped_locals driver tests check repeated labels and visibility.

## Forwarding a size requirement

Run `fe test --backend native forward_count.fe`. On f12fe425a6 the
forwarder calls first before invoking a callback. The checker rejects
the forwarded bound with 8-0093. Replacing `scoped(|| quote stmts { return })`
with `quote stmts { return }` passes. The callback captures nothing.

The closure and its enclosing function share typed expression tables.
The checker now looks up the enclosing declaration when discharging
those calls for a closure. The example passes. Removing the bound or
weakening it to `M >= 0` still gives 8-0093.

A separate case remains. In `first([3; M/2])` the parameter of
`first` becomes a computed constant. The caller's `where M/2 > 0`
does not match it syntactically after substitution. The register
generator names this quantity with a defaulted parameter and checks
both positivity and exact coverage.
