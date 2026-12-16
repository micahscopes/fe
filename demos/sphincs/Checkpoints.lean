import Std

/- A step can inspect the absolute index. No associativity, commutativity
   or invertibility of the step itself is assumed. At a cut, the client
   must preserve the full value of α, such as a permutation state, or
   the digest with the same immutable label and seed. -/
namespace Checkpoints

variable {α : Type} (step : Nat → α → α)

def run (first : Nat) (x : α) : Nat → α
  | 0 => x
  | n+1 => step (first+n) (run first x n)

theorem append (first a b : Nat) (x : α) :
    run step first x (a+b) =
      run step (first+a) (run step first x a) b := by
  induction b with
  | zero => rfl
  | succ b ih =>
    rw [← Nat.add_assoc, run, run, ih, Nat.add_assoc]

def split (first a b c : Nat) (x : α) : α × α × α :=
  let u := run step first x a
  let v := run step (first+a) u b
  (u, v, run step (first+a+b) v c)

theorem publications (first a b c : Nat) (x : α) :
    split step first a b c x =
      (run step first x a, run step first x (a+b),
       run step first x (a+b+c)) := by
  rw [append step first (a+b) c, append step first a b, ← Nat.add_assoc]
  rfl

-- Dropping absolute indices breaks composition even for a total step.
example : run (fun i x => i+x) 0 0 3 ≠
    run (fun i x => i+x) 0 (run (fun i x => i+x) 0 0 1) 2 := by decide

-- A requested boundary leaves either the prefix or the suffix unsplit.
-- The other side needs at least half its length in one of the two passes.
def lowerBound (n k : Nat) : Nat :=
  min (max k ((n-k+1)/2)) (max ((k+1)/2) (n-k))

def peak (a b c : Nat) : Nat := max a (max b c)

theorem necessary (n k a b c : Nat) (total : a+b+c = n)
    (seen : a = k ∨ a+b = k) : lowerBound n k ≤ peak a b c := by
  unfold lowerBound peak
  omega

theorem optimal (n k a b c : Nat) (tight : peak a b c = lowerBound n k)
    (x y z : Nat) (total : x+y+z = n) (seen : x = k ∨ x+y = k) :
    peak a b c ≤ peak x y z := by
  rw [tight]
  exact necessary n k x y z total seen

#print axioms necessary
#print axioms publications
end Checkpoints

namespace Checkpoints
variable {α : Type} (step : Nat → α → α)

/-- A region of twice the pass limit has exactly one two-pass split.
    Only a reader at that split can run immediately without a third pass. -/
theorem midpoint {limit a b : Nat} (size : a+b = limit+limit)
    (left : a ≤ limit) (right : b ≤ limit) : a = limit ∧ b = limit := by
  omega

/-- Preserve a full intermediate value during whichever pass contains
    the requested step. At the midpoint the endpoint itself suffices. -/
def retained (first limit k : Nat) (x : α) : α × α :=
  if k ≤ limit then
    let (saved, _, final) := split step first k (limit-k) limit x
    (saved, final)
  else
    let (_, saved, final) := split step first limit (k-limit) (limit+limit-k) x
    (saved, final)

theorem retainedMeaning (first limit k : Nat) (within : k ≤ limit+limit) (x : α) :
    retained step first limit k x =
      (run step first x k, run step first x (limit+limit)) := by
  unfold retained
  split
  · rw [publications, show k+(limit-k) = limit by omega]
  · rw [publications, show limit+(k-limit) = k by omega,
        show k+(limit+limit-k) = limit+limit by omega]

#print axioms midpoint
#print axioms retainedMeaning
end Checkpoints
