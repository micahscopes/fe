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

namespace Orbit.Preview

-- Columns 0 through 5 contain respectively 1 through 6 products of
-- fractional digits. The guard in column 6 is retained.
def omitted (a b c d e f : Nat) : Nat :=
  a + 8192 * (b + 8192 * (c + 8192 * (d + 8192 * (e + 8192 * f))))

theorem tailBound (a b c d e f : Nat)
    (ha : a ≤ 8191^2) (hb : b ≤ 2*8191^2) (hc : c ≤ 3*8191^2)
    (hd : d ≤ 4*8191^2) (he : e ≤ 5*8191^2) (hf : f ≤ 6*8191^2) :
    omitted a b c d e f < 6 * 8192^7 := by
  unfold omitted
  omega

-- Four product tails plus two guard floors and two coordinate
-- truncations. The charge of 32 Q91 units equals one Q86 unit.
theorem localCharge (xx yy xy yx : Nat)
    (hxx : xx < 6 * 8192^7) (hyy : yy < 6 * 8192^7)
    (hxy : xy < 6 * 8192^7) (hyx : yx < 6 * 8192^7) :
    xx + yy + xy + yx + 4*8192^7 < 32*8192^7 := by
  omega

theorem outward (radius factor : Nat) :
    radius * factor + 8192 ≤ (radius * factor / 8192 + 2) * 8192 := by
  omega

theorem rescale (radius : Nat) : radius ≤ (radius / 8192 + 1) * 8192 := by
  omega

#print axioms tailBound
#print axioms localCharge
#print axioms outward
#print axioms rescale
end Orbit.Preview

namespace Orbit.Preview

-- In Q26, squaring changes the unit to Q52. Each high product
-- is a Q20 value. The rounded margin encloses both thresholds.
theorem squareMargin (d : Nat) (h : d ≤ 2^26) :
    4 * 2^26 * d + d*d ≤ ((5*d+63)/64) * 2^32 := by
  have bound := Nat.mul_le_mul_right d h
  omega

-- Two products each lose their low 32 bits.
theorem highSum (x y : Nat) :
    (x/2^32 + y/2^32)*2^32 ≤ x+y ∧
    x+y < (x/2^32 + y/2^32 + 2)*2^32 := by
  omega

-- Outward projection at Q60. hi is the top word of the radius.
theorem highRadius (hi lo : Nat) (h : lo < 2^32) :
    hi*2^32 + lo < (hi/4+1)*2^34 ∧
    hi*2^32 + lo < (hi/32768+1)*2^47 := by
  omega

#print axioms squareMargin
#print axioms highSum
#print axioms highRadius
end Orbit.Preview
