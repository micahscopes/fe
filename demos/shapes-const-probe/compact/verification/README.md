# Two stores observed through a heap continuation

This external client uses sonatina-verification at b7d947d950d91e7e1503de7cab49ebbb6d0a1456 and Lean 4.29.0. Build Sonatina.Core.HeapMachine with that repository’s pinned Lean, then from its Lake workspace run the following with PROBE set to the absolute directory containing this file.

```sh
lake env lean -DautoImplicit=false -DrelaxedAutoImplicit=false -DwarningAsError=true \
    --root="$PROBE" "$PROBE/WritePair.lean"
```

The local check compiled the import closure directly with the same pinned compiler and strict flags, then ran the probe with LEAN_PATH pointing at those artifacts. Check every printed axiom report. This is a client experiment outside the verification repository, with no upstream changes or full repository gate implied.

The two distinct stores give the same stop or success, result and selected final heap cell for every observer key and arbitrary following free heap computation. The proof handles missing ownership via the machine’s stop behavior. A separated pair of singleton cells supplies distinctness via Heap.pointsToStarNe. A same-key counterexample distinguishes opposing values.

This observation is weaker than identity of complete runs in Machine.congruence. No function extensionality is assumed. The disjoint address result in ../Layer.lean uses a different toolchain and axioms. Linking it into this constructive proof is an open obligation.
