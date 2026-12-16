import Std

/-- The two unsigned comparisons in the experimental reduction choose a representable
    multiple. Word subtraction agrees with natural subtraction here. -/
theorem boundedReduction (x d : Nat) (hx : x < 2^32)
    (lo : 2*d < 2^32) (hi : 2^32 ≤ 3*d) :
    let m := if x < 2*d then (if x < d then 0 else d) else 2*d
    m ≤ x ∧ m < 2^32 ∧ x - m = x % d := by
  dsimp
  by_cases h : x < d
  · rw [Nat.mod_eq_of_lt h]
    simp [h, show x < 2*d by omega]
  rw [Nat.mod_eq_sub_mod (show d ≤ x by omega)]
  by_cases k : x < 2*d
  · rw [Nat.mod_eq_of_lt (show x-d < d by omega)]
    simp [k,h]
    omega
  rw [Nat.mod_eq_sub_mod (show d ≤ x-d by omega),
      Nat.mod_eq_of_lt (show x-d-d < d by omega)]
  simp [k]
  omega

#print axioms boundedReduction
