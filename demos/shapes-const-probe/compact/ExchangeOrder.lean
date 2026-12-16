import Std

/- Abstract single-page exchange schedule. All lanes cross a barrier
   between successive epochs. Each round writes scratch and the failure
   word, then reads them. Publication uses only local values and reads
   the final failure word. The terminal epoch has no scratch writes. -/
namespace ExchangeOrder

def writeEpoch (round : Nat) := 2 * round
def readEpoch (round : Nat) := 2 * round + 1
def barriers (rounds : Nat) := 2 * rounds - 1

theorem visible (round : Nat) : writeEpoch round < readEpoch round := by
  unfold writeEpoch readEpoch
  omega

theorem noReuse (i j : Nat) (later : i < j) : readEpoch i < writeEpoch j := by
  unfold writeEpoch readEpoch
  omega

theorem covered (i rounds : Nat) (present : i < rounds) :
    readEpoch i ≤ barriers rounds := by
  unfold readEpoch barriers
  omega

theorem lastRead (rounds : Nat) (positive : 0 < rounds) :
    readEpoch (rounds - 1) = barriers rounds := by
  unfold readEpoch barriers
  omega

/-- Under a single shared page, a cross-lane dependency in both
    directions at each reuse forces at least this many epoch boundaries.
    A layout that proves independence can weaken these premises. -/
theorem lowerBound (w r : Nat → Nat) (n : Nat)
    (visibleAt : ∀ i, i ≤ n → w i < r i)
    (reuseAt : ∀ i, i < n → r i < w (i + 1)) :
    barriers (n + 1) ≤ r n := by
  unfold barriers
  induction n with
  | zero => have := visibleAt 0 (by omega); omega
  | succ n ih =>
    have prev := ih (fun i h => visibleAt i (by omega)) (fun i h => reuseAt i (by omega))
    have next := visibleAt (n+1) (by omega)
    have gap := reuseAt n (by omega)
    omega

#print axioms lowerBound
end ExchangeOrder
