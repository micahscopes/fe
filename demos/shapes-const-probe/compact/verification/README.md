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

## Packed workgroup masks

Use Lean 4.35.0 in the compact directory with D set to a build
directory and SHADERS pointing to the cooperative_tile WGSL exports.

```sh
export LEAN_PATH="$D"
lean -o "$D/Layer.olean" Layer.lean
lean -DwarningAsError=true -o "$D/Packed.olean" Packed.lean
node packed-certificate.mjs "$SHADERS" > "$D/PackedTables.lean"
lean -DwarningAsError=true "$D/PackedTables.lean"
```

Packed.address_eq identifies the interleaved group and lane fields with
Layer.embed. Packed.both recovers the two division-based phase exponents
from the union mask. Packed.workgroup combines these facts and bounds
the products so reduction modulo 2^32 preserves them. The hypotheses
cover all 64 lanes, all seven steps and every legal group and start.
Here s is the start, j is the step and s+t is the group index width.

The extractor reads literal arguments of cached_region in five shaders.
Lean independently builds the shapes, descends to the composition at
each cut, checks all table words and specializes the theorem to each
table. In the negative check, replacing the 4M layer-two word 3145731
with 3145730 makes the kernel decide that the table check is false.

The trust boundary includes extraction and connecting the model to the
Fe and WGSL operations. The shader digests identify the exact inputs.
The proof covers addresses and exponents. It does not verify barrier
execution, field multiplication, general compiler lowering or hardware.

## Two butterflies per lane

Run from the compact directory with Lean 4.35.0 and a fresh output
directory D. WASM is the compact module used by route_probe.mjs.

```sh
export LEAN_PATH="$D"
lean -o "$D/Layer.olean" Layer.lean
lean -DwarningAsError=true -o "$D/Owners.olean" Owners.lean
node owner-certificate.mjs "$WASM" > "$D/OwnerPlan.lean"
lean -DwarningAsError=true "$D/OwnerPlan.lean"
```

The checked-in OwnerPlan.lean records one synthesis build. Its header
includes the Wasm digest. Rebuild the certificate when the module changes.
The adapter reads the same seven masks and eight six-column maps as
the shader generator in basis mode. It proposes inverse maps. Lean
checks both inverse equations at each cut, the initial load layout,
and 896 ordered reads against logical digit insertion. Two negative
examples substitute a different legal shuffle distance and a permutation
belonging to another cut. Both fail the route check.

Owners.atCut proves agreement with Layer.tiled at every round by induction.
The generated globalResult connects that replay to Layer.whole for any
total butterfly function, including one sensitive to phase and port order.
The mixed22 theorem instantiates the two cooperative regions beginning
at layers 0 and 9 in the 4,194,304-point schedule. It establishes the
global distance and output bounds. The separate theorem proves distinct
destinations for distinct physical writers within a dispatch.

Replaying the recorded module through route_probe.mjs with direct8 basis
reproduced the two benchmark shaders byte for byte. Their SHA-256 digests
in order of starting layer were

```text
94521a1d311ca900970871169a0460e5712147599e5a00dc9e307521d2dad898  placed-4-0.wgsl
f9ce6622e22b3fb7705dedd129a559c645fd5230df447b1b83b5661b2f7b6ea0  placed-4-9.wgsl
```

The proof models a full 32-lane subgroup with simultaneous exchanges.
It assumes the arithmetic and the phase function supplied by the caller.
It establishes no claim about fault propagation, collective participation,
GPU code generation, timing or the field implementation. The finite check
uses propext. The value and separation proofs also use Classical.choice
and Quot.sound.
