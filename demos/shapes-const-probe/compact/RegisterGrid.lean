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

-- Routing the upper four results of the first invocation. For each
-- original layer-one input pair, the second argument is half a vector
-- away and the two output slots are adjacent in the snapshot.
def saved (cols lanes lane col pair port : Nat) :=
  ((lane + pair * lanes) * cols + col) * 2 + port

theorem pair_distance (cols lanes lane col pair : Nat) :
    (lane + (pair + 2) * lanes) * cols + col =
    (lane + pair * lanes) * cols + col + 2 * lanes * cols := by
  grind

-- The physical writer has a left inverse at every supported size.
theorem saved_owner (cols lanes lane col pair port : Nat)
    (shape : (cols = 1024 ∧ lanes = 16) ∨ (cols = 256 ∧ lanes = 64) ∨
             (cols = 64 ∧ lanes = 256))
    (hl : lane < lanes) (hc : col < cols) (hp : pair < 2) (ho : port < 2) :
    let slot := saved cols lanes lane col pair port
    slot < 65536 ∧ slot % 2 = port ∧ slot / 2 % cols = col ∧
    slot / (2 * cols) % lanes = lane ∧ slot / (2 * cols * lanes) = pair := by
  rcases shape with ⟨rfl,rfl⟩ | ⟨rfl,rfl⟩ | ⟨rfl,rfl⟩ <;> simp [saved] <;> omega

-- The same two child results supply the observation and the join.
-- No property of the butterfly or field is needed for this projection.
theorem observations {A B C : Type} (child : A → A → B) (join : B → B → C)
    (a b c d : A) :
    (let even := child a c
     let odd := child b d
     (join even odd, even, odd)) =
    (join (child a c) (child b d), child a c, child b d) := rfl

#print axioms saved_owner
#print axioms pair_distance
#print axioms observations
#print axioms factors
#print axioms phase
#print axioms scratch
#print axioms root
end RegisterGrid
