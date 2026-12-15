# Two stores observed through a heap continuation

This external client uses sonatina-verification at b7d947d950d91e7e1503de7cab49ebbb6d0a1456 and Lean 4.29.0. Build Sonatina.Core.HeapMachine with that repository’s pinned Lean, then from its Lake workspace run the following with PROBE set to the absolute directory containing this file.

```sh
lake env lean -DautoImplicit=false -DrelaxedAutoImplicit=false -DwarningAsError=true \
    --root="$PROBE" "$PROBE/WritePair.lean"
```

The local check compiled the import closure directly with the same pinned compiler and strict flags, then ran the probe with LEAN_PATH pointing at those artifacts. Check every printed axiom report. This is a client experiment outside the verification repository, with no upstream changes or full repository gate implied.

The two distinct stores give the same stop or success, result and selected final heap cell for every observer key and arbitrary following free heap computation. The proof handles missing ownership via the machine’s stop behavior. A separated pair of singleton cells supplies distinctness via Heap.pointsToStarNe. A same-key counterexample distinguishes opposing values.

This observation is weaker than identity of complete runs in Machine.congruence. No function extensionality is assumed. The disjoint address result in ../Layer.lean uses a different toolchain and axioms. Linking it into this constructive proof is an open obligation.

## Leading register schedule

From the compact directory, use Lean 4.35.0, Node and a Wasm-enabled
Fe CLI. Set D to an empty directory for build outputs.

```sh
export LEAN_PATH="$D"
lean -o "$D/Layer.olean" Layer.lean
lean -DwarningAsError=true -o "$D/Leading.olean" Leading.lean
fe build --backend wasm -O 0 --emit wasm --out-dir "$D" .
node leading-certificate.mjs "$D"/*.wasm > "$D/LeadingPlan.lean"
lean -DwarningAsError=true "$D/LeadingPlan.lean"
```

The Fe generator and trace share leading_op. Four records give the
source pair, destinations and local exponents. The JavaScript adapter
checks their bounds and prints closed data with a fixed theorem.
Lean replays the records with arbitrary scratch contents and checks
each output against the two-layer global computation at every stride.
The field assumption is that exponent zero acts as identity. Addition
and subtraction can be any total ordered pair of operations.

This checks mathematical values for a private leading region with a
four-point first subtree. It assumes the shape guard and valid inputs.
It does not prove that Fe quotation, Wasm, GPU lowering or field arithmetic
implement the model, or license dropping faults or visible writes.
