# Scope of the shape laws

Run `lean Composition.lean` with Lean 4.35.0. Only Std is required.

* phaseMod checks the exponent identity behind the split in
  ingots/structure/src/fft.fe. The three terms represent the column
  transform, twiddle, and row transform. Turning this into a proof about
  field values still needs roots, indexing bijections and finite sums.
* scanWithCache states how to scan concatenated inputs when the summary
  of the left part is cached. The seed is arbitrary. The law uses
  associativity and a right identity and preserves operand order.
* rotation reassociates an ordered subtree summary around two pivots.
  It is independent of balancing policy. It says nothing about the
  cost or probability distribution of treap operations.

These lemmas have no generated Fe input. A first correspondence target
is the concrete Pair and Comp scan at a fixed shape with a bounded
operation. Check the actual exported body and indexing order against
scanWithCache, including overflow and fault behavior. Independently
validate generated schedule metadata before timing a candidate.
