import Std

/- Reader obligations at successive layer outputs. The interior list stops
   before the final output of a pass. The tail starts with that output.
   This model uses natural numbers and a common exchange representation. -/
namespace Readers

inductive Reader where
  | hidden
  | copy (cost : Nat)
  | mandatory

def price : List Reader → Nat
  | [] => 0
  | .copy n :: xs => n + price xs
  | _ :: xs => price xs

def free : List Reader → Nat
  | [] => 0
  | .mandatory :: _ => 0
  | _ :: xs => free xs + 1

/-- The pass can hide its interior only if every interior observer
    can instead take a published copy. The endpoint may be mandatory. -/
theorem legal (inside tail : List Reader) :
    inside.length ≤ free (inside ++ tail) ↔ Reader.mandatory ∉ inside := by
  induction inside with
  | nil => simp
  | cons r xs ih =>
    cases r <;> simp [free, ih]

theorem addPrice (xs ys : List Reader) :
    price (xs ++ ys) = price xs + price ys := by
  induction xs with
  | nil => simp [price]
  | cons r xs ih => cases r <;> simp [price, ih, Nat.add_assoc]

/-- The subtraction performed at each candidate charges no endpoint,
    even if its reader would otherwise require an expensive copy. -/
theorem charge (inside : List Reader) (endpoint : Reader) (rest : List Reader) :
    price (inside ++ endpoint :: rest) - price (endpoint :: rest) = price inside := by
  rw [addPrice, Nat.add_sub_cancel]

/-- A local Bellman inequality gives a lower bound for every complete
    legal cover. The edge relation includes the publication obligations.
    A path taking equality at each step attains the bound. -/
inductive Path (edge : Nat → Nat → Nat → Prop) : Nat → Nat → Nat → Prop where
  | done (i : Nat) : Path edge i i 0
  | step {i j k w t} : edge i j w → Path edge j k t → Path edge i k (w+t)

theorem optimal {edge : Nat → Nat → Nat → Prop} (value : Nat → Nat)
    (bound : ∀ i j w, edge i j w → value i ≤ w + value j)
    {start finish cost : Nat} (terminal : value finish = 0)
    (chosen : Path (fun i j w => edge i j w ∧ value i = w + value j) start finish cost) :
    Path edge start finish cost ∧ ∀ alt, Path edge start finish alt → cost ≤ alt := by
  have exactCost : Path edge start finish cost ∧ value start = cost := by
    induction chosen with
    | done i => exact ⟨.done i, terminal⟩
    | step h _ ih =>
      obtain ⟨p, e⟩ := ih terminal
      exact ⟨.step h.1 p, h.2.trans (congrArg (_ + ·) e)⟩
  refine ⟨exactCost.1, ?_⟩
  rw [← exactCost.2]
  clear exactCost chosen
  intro alt path
  induction path with
  | done i => exact Nat.le_of_eq terminal
  | step h _ ih =>
    exact Nat.le_trans (bound _ _ _ h) (Nat.add_le_add_left (ih terminal) _)

end Readers
#print axioms Readers.legal
#print axioms Readers.charge
#print axioms Readers.optimal
