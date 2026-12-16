import Std

namespace UnitPorts

-- The Fe layer interprets a slot as a prefix digit and a suffix digit.
def phase (p before after slot : Nat) :=
  (slot % p / before) * (slot / p / after) * before * after

-- Both halves end on a full prefix. Thus each factor at the endpoint
-- dominates its value on every slot of that port.
theorem maximum (p before after last slot : Nat)
    (hp : 0 < p) (endDigit : last % p = p - 1) (le : slot ≤ last) :
    phase p before after slot ≤ phase p before after last := by
  have digit : slot % p ≤ last % p := by
    have := Nat.mod_lt slot hp
    omega
  exact Nat.mul_le_mul_right _ (Nat.mul_le_mul_right _ (Nat.mul_le_mul
    (Nat.div_le_div_right digit)
    (Nat.div_le_div_right (Nat.div_le_div_right le))))

theorem identity (p before after last slot : Nat)
    (hp : 0 < p) (endDigit : last % p = p - 1) (le : slot ≤ last)
    (zero : phase p before after last = 0) (root : Nat) :
    root ^ phase p before after slot = 1 := by
  have h := maximum p before after last slot hp endDigit le
  rw [show phase p before after slot = 0 by omega, Nat.pow_zero]

theorem endpoints : ∀ d : Fin 16,
    32767 % (2^d.val) = 2^d.val - 1 ∧
    65535 % (2^d.val) = 2^d.val - 1 := by decide +kernel

#print axioms identity
#print axioms endpoints
end UnitPorts
