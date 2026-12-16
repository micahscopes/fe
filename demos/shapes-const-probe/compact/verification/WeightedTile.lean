import Montgomery
import OwnerPlan

namespace BabyBear
open Layer Layer.Owners CyclicSquare

-- Indexed by round, global butterfly and input port. Keep table contents
-- arbitrary so a change of shape does not require re-proving the exchange.
abbrev Table := Nat → Nat → Nat → Nat
abbrev Choice := Nat → Nat → Nat → Bool

def wordPair (choose : Choice) (table : Table) : Butterfly Nat :=
  fun d i a b port =>
    let x := scaled (choose d i 0) a (table d i 0)
    let y := scaled (choose d i 1) b (table d i 1)
    if port = 0 then subtract (x+y)
    else if x ≥ y then x-y else x+P-y

def fieldPair (table : Table) : Butterfly Nat :=
  fun d i a b port =>
    let x := mont (Fin.ofNat P a) (Fin.ofNat P (table d i 0))
    let y := mont (Fin.ofNat P b) (Fin.ofNat P (table d i 1))
    if port = 0 then (x+y).val else (x-y).val

theorem difference (x y : K) :
    (if x.val ≥ y.val then x.val-y.val else x.val+P-y.val) = (x-y).val := by
  rw [Fin.val_sub]
  have hx : x.val < P := x.isLt
  have hy : y.val < P := y.isLt
  change _ = (P-y.val+x.val)%P
  rw [← once _ (by omega)]
  unfold subtract
  split <;> split <;> omega

theorem substitute (choose : Choice) (table : Table) :
    wordPair choose table = fieldPair table := by
  funext d i a b port
  unfold wordPair fieldPair
  simp only [scaled_eq]
  split
  · rw [Fin.val_add, once]
    rw [Nat.two_mul]
    exact Nat.add_lt_add (Fin.isLt _) (Fin.isLt _)
  · exact difference _ _

/-- The physical replay can change the carry order separately at each
    operand. The global reference uses only the field specification. -/
theorem weightedTile (choose : Choice) (table : Table) (input : Nat → Nat)
    (r start i j : Nat) (hr : r < 32768) (hi : i < 64) (hj : j < 2)
    (hs : start = 0 ∨ start = 9) :
    let t := 32768 / 2^start
    let dst := writeSlot r start 7 (owner emitted 7 i + 64*j)
    dst < 4194304 ∧
    run emitted (wordPair choose table) input r start t 7 i j =
      whole (fieldPair table) input start 2097152 7 dst := by
  rw [substitute]
  exact mixed22 _ _ _ _ _ _ hr hi hj hs

#print axioms substitute
#print axioms weightedTile
end BabyBear
