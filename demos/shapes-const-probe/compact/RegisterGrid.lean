import Std

namespace RegisterGrid

-- Input n = row * side + col. Output k = second * side + first.
-- The two length-side transforms and their cross twist supply exactly
-- the direct DFT exponent modulo the order of the enclosing root.
theorem factors (side row col first second : Nat) :
    ((row * side + col) * (second * side + first)) % (side * side) =
    (side * (row * first + col * second) + col * first) % (side * side) := by
  have e : (row * side + col) * (second * side + first) =
      (side * (row * first + col * second) + col * first) +
      (row * second) * (side * side) := by
    grind
  rw [e, Nat.add_mul_mod_self_right]

-- At a join, the prefix digit selects the root applied to a child.
-- The inner four-point transform contributes the next output digit.
theorem phase (stride digit low high step : Nat) :
    digit * (low + stride * high) * step =
    digit * low * step + digit * high * (stride * step) := by
  grind

def scatter (stride lane port : Nat) :=
  lane / stride * (4 * stride) + lane % stride + port * stride

def decode (stride index : Nat) :=
  (index / (4 * stride) * stride + index % stride, index / stride % 4)

-- All nonterminal register rounds. The inverse recovers both the
-- original lane and the exact output port. This also rules out races.
theorem scratch (s lane port : Nat) (hs : s = 1 ∨ s = 4 ∨ s = 16)
    (hl : lane < 64) (hp : port < 4) :
    scatter s lane port < 256 ∧ decode s (scatter s lane port) = (lane, port) := by
  rcases hs with rfl | rfl | rfl <;> simp [scatter, decode] <;> omega

-- The factorization uses the same fourth root at every local join.
theorem root (s : Nat) (hs : s = 1 ∨ s = 4 ∨ s = 16 ∨ s = 64) :
    s * (65536 / (4 * s)) = 16384 := by
  rcases hs with rfl | rfl | rfl | rfl <;> decide

#print axioms factors
#print axioms phase
#print axioms scratch
#print axioms root
end RegisterGrid
