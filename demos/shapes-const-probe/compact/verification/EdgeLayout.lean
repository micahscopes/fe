import Std.Tactic.BVDecide

namespace FeNTT.Edge

abbrev Address := BitVec 32
inductive Layout where
  | natural | first | readOne | readThree | writeOne | writeThree

def exchange (a b mask : Nat) (x : Address) : Address :=
  let t := ((x >>> a) ^^^ (x >>> b)) &&& BitVec.ofNat 32 mask
  x ^^^ (t <<< a) ^^^ (t <<< b)

def place : Layout → Address → Address
  | .natural => id
  | .first => exchange 0 7 3
  | .readOne => exchange 2 15 1
  | .readThree => exchange 2 15 7
  | .writeOne => exchange 2 9 1
  | .writeThree => exchange 2 9 7

theorem involution (p : Layout) (x : Address) : place p (place p x) = x := by
  cases p <;> simp only [place, exchange, id_eq] <;> bv_decide

theorem bounded (p : Layout) (x : Address) (h : x < 4194304) :
    place p x < 4194304 := by
  cases p <;> simp only [place, exchange, id_eq] <;> bv_decide

theorem singleWriter (p : Layout) (x y : Address) (h : place p x = place p y) : x = y := by
  simpa only [involution] using congrArg (place p) h

-- A private intermediate may use its own representation. Preserve
-- both outer interfaces even when an adjacent pass changes layout.
variable {α : Type}
abbrev Vector (α : Type) := Address → α
def transport (p : Layout) (v : Vector α) : Vector α := fun x => v (place p x)
def implement (a b : Layout) (f : Vector α → Vector α) (v : Vector α) :=
  transport b (f (transport a v))

theorem cancel (p : Layout) (v : Vector α) :
    transport p (transport p v) = v := by
  funext x
  simp only [transport, involution]

theorem compose (a b c : Layout) (f g : Vector α → Vector α) (v : Vector α) :
    implement b c g (implement a b f v) = implement a c (g ∘ f) v := by
  simp only [implement, cancel, Function.comp_apply]

#print axioms compose
#print axioms bounded
#print axioms singleWriter
end FeNTT.Edge
