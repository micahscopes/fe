import Std

namespace Orbit

/-- The integer operation used by norm_q13. The choice of the positive
    estimate affects tightness only. All terms use the same Q13 grid. -/
def upper (x y t : Nat) := (x*x + y*y + t*t + (2*t-1)) / (2*t)

theorem normUpper (x y t : Nat) (ht : 0 < t) :
    x*x + y*y ≤ upper x y t * upper x y t := by
  let n := upper x y t
  have ceil : x*x + y*y + t*t ≤ 2*t*n := by
    let a := x*x + y*y + t*t + (2*t-1)
    have div : 2*t*n + a%(2*t) = a := Nat.div_add_mod a (2*t)
    have rem := Nat.mod_lt a (show 0 < 2*t by omega)
    unfold a at *
    omega
  have cross : 2*t*n ≤ n*n + t*t := by
    rcases Nat.le_total n t with h | h
    · obtain ⟨d, hd⟩ := Nat.exists_eq_add_of_le h
      rw [hd]
      grind
    · obtain ⟨d, hd⟩ := Nat.exists_eq_add_of_le h
      rw [hd]
      grind
  exact Nat.le_of_add_le_add_right (Nat.le_trans ceil cross)

/-- No intermediate sum or product in the numerator needs a wide word. -/
theorem fits (x y t : Nat) (hx : x ≤ 24576) (hy : y ≤ 24576) (ht : t ≤ 33792) :
    x*x + y*y + t*t + (2*t-1) < 2^32 := by
  have a := Nat.mul_le_mul hx hx
  have b := Nat.mul_le_mul hy hy
  have c := Nat.mul_le_mul ht ht
  omega

#print axioms normUpper
#print axioms fits
end Orbit
