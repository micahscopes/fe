import Std

/- The backend interleaves T tiles. Every logical lane owns two
   adjacent scratch words. This covers addressing, not synchronization. -/
namespace Striped

theorem logical_bounds (t x : Nat) (ht : 0 < t) (hx : x < 64*t) :
    x % t < t ∧ x / t < 64 ∧ x / t * t + x % t = x := by
  refine ⟨Nat.mod_lt x ht, (Nat.div_lt_iff_lt_mul ht).mpr hx, ?_⟩
  rw [Nat.mul_comm, Nat.add_comm, Nat.mod_add_div]

theorem physical_bounds (t lane tile : Nat) (hl : lane < 64) (hi : tile < t) :
    lane*t + tile < 64*t ∧ (lane*t + tile) % t = tile ∧ (lane*t + tile) / t = lane := by
  have ht : 0 < t := by omega
  constructor
  · have h := Nat.mul_le_mul_right t (show lane+1 ≤ 64 by omega)
    rw [Nat.add_mul, Nat.one_mul] at h
    omega
  · rw [Nat.add_comm, Nat.mul_comm lane t, Nat.add_mul_mod_self_left,
        Nat.add_mul_div_left _ _ ht, Nat.div_eq_of_lt hi, Nat.mod_eq_of_lt hi]
    simp

theorem scratch (tile lane port : Nat) (hl : lane < 64) (hp : port < 2) :
    (128*tile + 2*lane + port) / 128 = tile ∧
    (128*tile + 2*lane + port) % 128 = 2*lane + port := by omega

theorem disjoint (a b i j : Nat) (hab : a ≠ b) (hi : i < 128) (hj : j < 128) :
    128*a+i ≠ 128*b+j := by omega

#print axioms logical_bounds
#print axioms physical_bounds
#print axioms scratch
#print axioms disjoint
end Striped
