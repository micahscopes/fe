import Std

/- A cut chooses the number of simultaneous values. An implementation has a
   positive per-value footprint and a local cost. Work varies by cut,
   as in ordered scan. Cut ranges over the admitted nonzero depths. Natural numbers assume no overflow.
   This proves the optimization rule, not correctness of GPU compilation. -/
namespace Nested

variable {Cut Impl : Type}
variable (width : Cut → Nat) (words cost : Impl → Nat)
variable (overhead : Cut → Nat) (work : Cut → Nat) (budget : Nat)

def fits (d : Cut) (i : Impl) := 0 < words i ∧ words i * width d ≤ budget

def score (d : Cut) (i : Impl) := work d * cost i + overhead d

/-- Only feasible cuts need a local optimum. This allows a planner to report
    infeasible subproblems without fabricating feasible implementations. -/
theorem compose (choose : Cut → Impl) (best : Cut)
    (positive : ∀ d, 0 < width d)
    (inner : ∀ d i, 0 < words i → words i ≤ budget / width d →
      0 < words (choose d) ∧ words (choose d) ≤ budget / width d ∧ cost (choose d) ≤ cost i)
    (feasible : fits width words budget best (choose best))
    (outer : ∀ d, fits width words budget d (choose d) →
      score cost overhead work best (choose best) ≤ score cost overhead work d (choose d)) :
    fits width words budget best (choose best) ∧
    ∀ d i, fits width words budget d i →
      score cost overhead work best (choose best) ≤ score cost overhead work d i := by
  refine ⟨feasible, ?_⟩
  intro d i h
  have ⟨valid, ok, cheaper⟩ := inner d i h.1 ((Nat.le_div_iff_mul_le (positive d)).mpr h.2)
  exact Nat.le_trans (outer d ⟨valid, (Nat.le_div_iff_mul_le (positive d)).mp ok⟩)
    (Nat.add_le_add_right (Nat.mul_le_mul_left (work d) cheaper) _)

/-- Substitution of equivalent arithmetic operations across an arbitrary
    sequence of steps. The interpreter can also be instantiated by a cut. -/
theorem replay {A Step : Type} (left right : A → Step → A)
    (same : ∀ x s, left x s = right x s) (steps : List Step) (x : A) :
    steps.foldl left x = steps.foldl right x := by
  induction steps generalizing x with
  | nil => rfl
  | cons s rest ih => simp only [List.foldl_cons, same, ih]
end Nested

#print axioms Nested.compose
#print axioms Nested.replay

namespace Nested
/-- Mathematical value of the four cross products in base 2^16. -/
theorem expand (al ah bl bh : Nat) :
    (al + ah*65536) * (bl + bh*65536) =
    al*bl + (ah*bl + al*bh)*65536 + (ah*bh)*(65536*65536) := by
  simp only [Nat.add_mul, Nat.mul_add]
  ac_rfl

/-- The serial carry schedule reconstructs the exact widening product. -/
theorem serial (al ah bl bh : Nat) :
    let low := al*bl
    let left := ah*bl + low/65536
    let right := al*bh + left%65536
    let high := ah*bh + left/65536 + right/65536
    low%65536 + right%65536*65536 + high*4294967296 =
      (al + ah*65536) * (bl + bh*65536) := by
  intro low left right high
  rw [expand]
  unfold high right left low
  omega

/-- The parallel carry schedule reconstructs the same product. -/
theorem parallel (al ah bl bh : Nat) :
    let low := al*bl
    let mid := low/65536 + (al*bh)%65536 + (ah*bl)%65536
    let high := ah*bh + (al*bh)/65536 + (ah*bl)/65536 + mid/65536
    low%65536 + mid%65536*65536 + high*4294967296 =
      (al + ah*65536) * (bl + bh*65536) := by
  intro low mid high
  rw [expand]
  unfold high mid low
  omega
end Nested

#print axioms Nested.serial
#print axioms Nested.parallel

namespace Nested
/-- All ordinary products and additions in both implementations fit in u32.
    The low-word shifts intentionally retain only the bottom sixteen bits
    before shifting. The final high word is bounded via the exact product. -/
theorem bounds (al ah bl bh : Nat)
    (a : al < 65536) (b : ah < 65536) (c : bl < 65536) (d : bh < 65536) :
    let low := al*bl
    let left := ah*bl + low/65536
    let right := al*bh + left%65536
    let mid := low/65536 + (al*bh)%65536 + (ah*bl)%65536
    low < 4294967296 ∧ al*bh < 4294967296 ∧ ah*bl < 4294967296 ∧
    ah*bh < 4294967296 ∧ left < 4294967296 ∧ right < 4294967296 ∧
    mid < 4294967296 ∧
    ah*bh + left/65536 + right/65536 < 4294967296 ∧
    ah*bh + (al*bh)/65536 + (ah*bl)/65536 + mid/65536 < 4294967296 := by
  have prod : ∀ x y : Nat, x < 65536 → y < 65536 → x*y ≤ 4294836225 := by
    intro x y hx hy
    exact Nat.mul_le_mul (show x ≤ 65535 by omega) (show y ≤ 65535 by omega)
  have h₀ := prod al bl a c
  have h₁ := prod ah bl b c
  have h₂ := prod al bh a d
  have h₃ := prod ah bh b d
  have full := Nat.mul_le_mul (show al + ah*65536 ≤ 4294967295 by omega)
    (show bl + bh*65536 ≤ 4294967295 by omega)
  have hs := serial al ah bl bh
  have hp := parallel al ah bl bh
  dsimp only at hs hp ⊢
  omega
end Nested
#print axioms Nested.bounds

/-- A parent may ask the right child for just its cheapest feasible
    implementation after fixing the left. Equivalence for every upper
    bound on work preserves both the minimum and infeasibility. All
    witnesses have the same external contract. Costs use exact naturals. -/
theorem Nested.residual {L R : Type} (lw lc : L → Nat) (rw rc : R → Nat)
    (pick : Nat → Option R)
    (optimal : ∀ n r, 0 < rw r → rw r ≤ n →
      ∃ s, pick n = some s ∧ 0 < rw s ∧ rw s ≤ n ∧ rc s ≤ rc r)
    (budget limit : Nat) :
    (∃ l r, 0 < lw l ∧ 0 < rw r ∧ lw l + rw r ≤ budget ∧ lc l + rc r ≤ limit) ↔
    (∃ l s, 0 < lw l ∧ lw l ≤ budget ∧ pick (budget - lw l) = some s ∧
      0 < rw s ∧ rw s ≤ budget - lw l ∧ lc l + rc s ≤ limit) := by
  constructor
  · rintro ⟨l, r, hl, hr, fits, cheap⟩
    obtain ⟨s, chosen, pos, room, better⟩ := optimal (budget - lw l) r hr (by omega)
    exact ⟨l, s, hl, by omega, chosen, pos, room, by omega⟩
  · rintro ⟨l, s, hl, under, _, hs, room, cheap⟩
    exact ⟨l, s, hl, hs, by omega, cheap⟩

#print axioms Nested.residual

namespace Nested

/-- Zero words denotes an absent implementation. Natural numbers assume
    representable sums in Fe. -/
structure Usage where
  words : Nat
  cost : Nat

def pairIn (budget : Nat) (a b : Usage) : Usage :=
  if 0 < a.words ∧ 0 < b.words ∧ a.words + b.words ≤ budget then
    ⟨a.words + b.words, a.cost + b.cost⟩
  else ⟨0, 0⟩

/-- Discarding an over-budget prefix cannot lose a feasible triple.
    This equality is pointwise in the three original menu entries. -/
theorem regroup (budget : Nat) (x y z : Usage) :
    pairIn budget (pairIn budget x y) z =
      pairIn budget x (pairIn budget y z) := by
  by_cases h : 0 < x.words ∧ 0 < y.words ∧ x.words + y.words ≤ budget <;>
    by_cases k : 0 < y.words ∧ 0 < z.words ∧ y.words + z.words ≤ budget <;>
    simp only [pairIn, h, k, ↓reduceIte] <;>
    (repeat' split) <;> simp_all [Nat.add_assoc] <;> omega

end Nested

#print axioms Nested.regroup

/-- If two candidates expose the same exit then the continuation must
    see the same availability and cost. It may distinguish different
    exits. Keeping a minimum at each reachable exit preserves the set
    of feasible work limits, including when every continuation is absent. -/
theorem Nested.byExit {Candidate Exit : Type}
    (allowed : Candidate → Prop) (slot : Candidate → Exit)
    (price : Candidate → Nat) (suffix : Exit → Option Nat)
    (chosen : Exit → Option Candidate)
    (optimal : ∀ x, allowed x →
      ∃ y, chosen (slot x) = some y ∧ allowed y ∧ slot y = slot x ∧ price y ≤ price x)
    (limit : Nat) :
    (∃ x n, allowed x ∧ suffix (slot x) = some n ∧ price x + n ≤ limit) ↔
    (∃ s y n, chosen s = some y ∧ allowed y ∧ slot y = s ∧
      suffix s = some n ∧ price y + n ≤ limit) := by
  constructor
  · rintro ⟨x, n, ok, next, fits⟩
    obtain ⟨y, picked, valid, same, cheaper⟩ := optimal x ok
    exact ⟨slot x, y, n, picked, valid, same, next, Nat.le_trans
      (Nat.add_le_add_right cheaper n) fits⟩
  · rintro ⟨s, y, n, _, valid, rfl, next, fits⟩
    exact ⟨y, n, valid, next, fits⟩

#print axioms Nested.byExit
