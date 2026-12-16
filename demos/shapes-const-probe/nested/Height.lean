import Std

namespace Scan

/-- A binary inclusive scan of n leaves, with at most h dependent
    joins and w compositions. Prepend the left total to each right
    prefix, including the right total. -/
inductive Cost : Nat → Nat → Nat → Prop where
  | leaf (h) : Cost h 1 0
  | join {h l r a b} : Cost h l a → Cost h r b → Cost (h+1) (l+r) (a+b+r)

/-- Charge k per leaf. On the right the parent join already paid
    one unit per leaf, so the child's remaining charge drops by one.
    At height zero a single leaf needs the entire charge waived. -/
def allowance : Nat → Nat → Nat
  | 0, k => k
  | _+1, 0 => 0
  | h+1, k+1 => allowance h (k+1) + allowance h k

theorem single (h k : Nat) : k ≤ allowance h k := by
  induction h with
  | zero => simp [allowance]
  | succ h ih =>
    cases k with
    | zero => exact Nat.zero_le _
    | succ k => rw [allowance]; omega

theorem lower {h n w : Nat} (t : Cost h n w) (k : Nat) :
    k*n ≤ w + allowance h k := by
  induction t generalizing k with
  | leaf h => simpa using single h k
  | @join h l r a b _ _ left right =>
    cases k with
    | zero => simp
    | succ k =>
      have hl := left (k+1)
      have hr := right k
      rw [allowance, Nat.mul_add, Nat.succ_mul k r]
      omega

theorem four {w : Nat} (t : Cost 4 16 w) : 32 ≤ w := by
  have h : 64 ≤ w + 32 := lower t 4
  omega

theorem five {w : Nat} (t : Cost 5 16 w) : 25 ≤ w := by
  have h : 32 ≤ w + 7 := lower t 2
  omega

theorem six {w : Nat} (t : Cost 6 16 w) : 24 ≤ w := by
  have h : 32 ≤ w + 8 := lower t 2
  omega

#print axioms four
#print axioms five
#print axioms six
end Scan
