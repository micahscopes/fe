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
