import Std

/- Independent lower bound for SEARCH65536. Leaves are radix-two factors.
   This checks mathematical costs, without assuming the Fe search is correct. -/
namespace Association

def charge (i k j : Nat) :=
  (2^k - 2^i) * (2^(16-k) - 2^(16-j)) * [0,1,5,2][k%4]!

inductive Cost : Nat → Nat → Nat → Prop
  | leaf (i : Nat) : Cost i (i+1) 0
  | join {i k j a b : Nat} : i < k → k < j → Cost i k a → Cost k j b →
      Cost i j (a+b+charge i k j)

-- A potential for each interval, in units of 4096. Only the starting
-- residue and the length matter because the price profile repeats.
def potential (i j : Nat) : Nat :=
  4096 * [[0,4,26,39,39,43,65,78,78,82,104,117,117,121,143,156],
          [0,20,32,32,36,58,71,71,75,97,110,110,114,136,149],
          [0,8,8,12,34,47,47,51,73,86,86,90,112,125],
          [0,0,4,26,39,39,43,65,78,78,82,104,117]][i%4]![j-i-1]!

private theorem base : ∀ i : Fin 16, potential i (i.val+1) = 0 := by native_decide

private theorem step : ∀ i k j : Fin 17, i < k → k < j →
    potential i j ≤ potential i k + potential k j + charge i k j := by native_decide

theorem bound {i j n : Nat} (t : Cost i j n) (h : j ≤ 16) : potential i j ≤ n := by
  induction t with
  | leaf i => exact Nat.le_of_eq (base ⟨i, by omega⟩)
  | @join i k j a b l r _ _ left right =>
    have s : potential i j ≤ potential i k + potential k j + charge i k j :=
      step ⟨i, by omega⟩ ⟨k, by omega⟩ ⟨j, by omega⟩ l r
    exact Nat.le_trans s (Nat.add_le_add (Nat.add_le_add (left (by omega)) (right h)) (Nat.le_refl _))

theorem optimal {n : Nat} (t : Cost 0 16 n) : 638976 ≤ n := by
  have h : potential 0 16 = 638976 := by decide
  exact h ▸ bound t (by decide)

-- Pair composed with ((Pair composed with Pair) composed with Pair).
private def zig (i : Nat) :=
  0 + ((0 + 0 + charge (i+1) (i+2) (i+3)) + 0 + charge (i+1) (i+3) (i+4))
    + charge i (i+1) (i+4)

private theorem block (i : Nat) : Cost i (i+4) (zig i) :=
  .join (k := i+1) (by omega) (by omega) (.leaf i)
    (.join (k := i+3) (by omega) (by omega)
      (.join (k := i+2) (by omega) (by omega) (.leaf (i+1)) (.leaf (i+2)))
      (.leaf (i+3)))

theorem attained : Cost 0 16 638976 := by
  have a := Cost.join (by decide : 8 < 12) (by decide : 12 < 16) (block 8) (block 12)
  have b := Cost.join (by decide : 4 < 8) (by decide : 8 < 16) (block 4) a
  exact Cost.join (by decide : 0 < 4) (by decide : 4 < 16) (block 0) b

end Association
