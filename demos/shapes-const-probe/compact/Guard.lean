import Std

/- Arithmetic obligations, independent of any one field provider.
   The Rust pass uses only guardedSub. The remaining lemmas spell out
   additional premises needed to remove more general carry guards. -/
namespace Guard

theorem guardedSub (x y : Int) (h : x ≥ y) :
    (if y > x then none else some (x - y)) = some (x - y) := by
  simp [show ¬y > x by omega]

theorem highWord (x y p : Nat) (hx : x < 2^32) (hy : y < p) :
    x * y / 2^32 < p := by
  apply (Nat.div_lt_iff_lt_mul (by decide : 0 < 2^32)).mpr
  rw [Nat.mul_comm p]
  exact Nat.lt_of_le_of_lt (Nat.mul_le_mul_right y (Nat.le_of_lt hx))
    (Nat.mul_lt_mul_of_pos_left hy (by decide))

theorem reduction (p hi qh carry : Nat) (hp : p < 2^31)
    (hh : hi < p) (hq : qh ≤ p) (hc : carry ≤ 1) :
    hi + qh < 2^32 ∧ hi + qh + carry < 2^32 := by omega

theorem addSub (p x y : Nat) (hp : p < 2^31) (hx : x < p) (hy : y < p) :
    x + y < 2^32 ∧ x + p < 2^32 ∧ y ≤ x + p := by omega

#print axioms guardedSub
#print axioms highWord
#print axioms reduction
#print axioms addSub
end Guard

namespace Guard

/-- Exact high halves for a residue product and the Montgomery correction.
The correction multiplier may be any word. No inverse property is needed
for the overflow checks or for closure after the final subtraction. -/
theorem reducedProduct (p x y q carry : Nat) (hp : p < 2^31)
    (hx : x < p) (hy : y < p) (hq : q < 2^32) (hc : carry ≤ 1) :
    let hi := x * y / 2^32
    let qh := q * p / 2^32
    let u := hi + qh + carry
    hi + qh < 2^32 ∧ u < 2^32 ∧ (if u ≥ p then u - p else u) < p := by
  have h₁ := highWord x y p (by omega) hy
  have h₂ : q * p / 2^32 < p := by
    apply (Nat.div_lt_iff_lt_mul (by decide : 0 < 2^32)).mpr
    rw [Nat.mul_comm p]
    exact Nat.mul_lt_mul_of_pos_right hq (by omega)
  dsimp
  split <;> omega

#print axioms reducedProduct
end Guard

namespace Guard

/-- Two comparisons suffice when an unsigned input is below three
    times the divisor. Subtraction in the selected arm never wraps. -/
theorem twoSubtract (x p : Nat) (h : x < 3*p) :
    (if x ≥ 2*p then x - 2*p else if x ≥ p then x-p else x) = x % p := by
  split
  · rw [Nat.mod_eq_sub_mod (show x ≥ p by omega),
        Nat.mod_eq_sub_mod (show x-p ≥ p by omega),
        Nat.mod_eq_of_lt (show x-p-p < p by omega)]
    omega
  · split
    · rw [Nat.mod_eq_sub_mod (show x ≥ p by omega),
          Nat.mod_eq_of_lt (show x-p < p by omega)]
    · exact (Nat.mod_eq_of_lt (by omega)).symm

theorem babyBearWord (x : Nat) (h : x < 2^32) :
    (if x ≥ 4026531842 then x - 4026531842 else
      if x ≥ 2013265921 then x-2013265921 else x) = x % 2013265921 :=
  twoSubtract x 2013265921 (by omega)

#print axioms babyBearWord
end Guard
