import Std

namespace RegisterGrid

-- Input row * cols + col. Output second * rows + first.
-- Each local root advances by the size of the complementary factor.
theorem factors (rows cols row col first second : Nat) :
    ((row * cols + col) * (second * rows + first)) % (rows * cols) =
    (cols * row * first + rows * col * second + col * first) % (rows * cols) := by
  have e : (row * cols + col) * (second * rows + first) =
      (cols * row * first + rows * col * second + col * first) +
      (row * second) * (rows * cols) := by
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
theorem scratch (size s lane port : Nat)
    (hs : (size = 64 ∧ (s = 1 ∨ s = 4)) ∨
          (size = 256 ∧ (s = 1 ∨ s = 4 ∨ s = 16)) ∨
          (size = 1024 ∧ (s = 1 ∨ s = 4 ∨ s = 16 ∨ s = 64)))
    (hl : lane < size / 4) (hp : port < 4) :
    scatter s lane port < size ∧ decode s (scatter s lane port) = (lane, port) := by
  rcases hs with ⟨rfl, rfl | rfl⟩ | ⟨rfl, rfl | rfl | rfl⟩ |
    ⟨rfl, rfl | rfl | rfl | rfl⟩ <;> simp [scatter, decode] <;> omega

-- The factorization uses the same fourth root at every local join.
theorem root (s : Nat) (hs : s = 1 ∨ s = 4 ∨ s = 16 ∨ s = 64 ∨ s = 256) :
    s * (65536 / (4 * s)) = 16384 := by
  rcases hs with rfl | rfl | rfl | rfl | rfl <;> decide

#print axioms factors
#print axioms phase
#print axioms scratch
#print axioms root
end RegisterGrid
