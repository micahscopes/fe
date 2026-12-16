import ArrayPaths

namespace PathPhase
open CyclicSquare Layer

def lane (s a w : Nat) := s / 2^a / 2^w * 2^a + s % 2^a
def localIndex (s a w : Nat) := s / 2^a % 2^w

theorem encode (s a w : Nat) :
    writeSlot (lane s a w) a w (localIndex s a w) = s := by
  have hd := digit (2^a) (s / 2^a / 2^w) (s % 2^a) (Nat.mod_lt _ (Nat.two_pow_pos _))
  unfold writeSlot lane localIndex
  rw [insertDigit, hd.1, hd.2, Nat.mod_mod, Nat.mul_right_comm,
    ← Nat.add_mul, Nat.mul_comm _ (2^w), Nat.div_add_mod, Nat.mul_comm _ (2^a), Nat.div_add_mod]

def region (rows : Rows) (a : Nat) : Butterfly K :=
  fun d => circuit rows (a+d)

def pass (rows : Rows) (a w : Nat) (input : Nat → K) (s : Nat) :=
  tiled (region rows a) input (lane s a w) a (2^(16-(a+w))) (2^(w-1)) w
    (localIndex s a w)

theorem fused (rows : Rows) (a depth : Nat) (input : Nat → K)
    (limit : a+(depth+1) ≤ 16) :
    pass rows a (depth+1) input = whole (region rows a) input a 32768 (depth+1) := by
  funext s
  unfold pass
  rw [Nat.add_sub_cancel, tileResult _ _ _ _ _ depth _
    (show localIndex s a (depth+1) < 2^(depth+1) from Nat.mod_lt _ (Nat.two_pow_pos _)), encode]
  rw [← Nat.pow_add, ← Nat.pow_add, show depth + (16-(a+(depth+1))+a) = 15 by omega]

theorem appendRegion (rows : Rows) (a w : Nat) (input : Nat → K) :
    whole (region rows a) (whole (circuit rows) input 0 32768 a) a 32768 w =
    whole (circuit rows) input 0 32768 (a+w) := by
  induction w with
  | zero => rfl
  | succ w ih =>
    rw [show a+w.succ = (a+w).succ by omega]
    conv => rhs; rw [whole]
    conv => lhs; rw [whole, ih]
    simp only [region, Nat.pow_zero, Nat.one_mul, Nat.pow_add]

def passes (rows : Rows) : List Nat → Nat → (Nat → K) → (Nat → K)
  | [], _, input => input
  | w::rest, a, input => passes rows rest (a+w) (pass rows a w input)

theorem partition (rows : Rows) (ws : List Nat) (input : Nat → K) (a : Nat)
    (positive : 0 ∉ ws) (extent : a + ws.sum = 16) :
    passes rows ws a (whole (circuit rows) input 0 32768 a) =
      whole (circuit rows) input 0 32768 16 := by
  induction ws generalizing a with
  | nil =>
    simp only [List.sum_nil, Nat.add_zero] at extent
    rw [extent, passes]
  | cons w rest ih =>
    simp only [List.mem_cons, not_or] at positive
    rw [List.sum_cons, ← Nat.add_assoc] at extent
    cases w with
    | zero => exact False.elim (positive.1 rfl)
    | succ depth =>
      rw [passes, fused _ _ _ _ (by omega), appendRegion, ih _ positive.2 extent]

theorem scheduled (rows : Rows) (ws : List Nat) (tree : Tree)
    (valid : Valid rows tree) (ok : aligned 0 65536 rows = true)
    (widths : 0 ∉ ws ∧ ws.sum = 16) (input : I → K) (k : I) :
    passes rows ws 0 (buffer input) k.val = fourier input k := by
  rw [← arrayFourier rows tree valid ok input k,
    ← partition rows ws (buffer input) 0 widths.1 (by rw [Nat.zero_add, widths.2])]
  rfl

#print axioms scheduled
end PathPhase
