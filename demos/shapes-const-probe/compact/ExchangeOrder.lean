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

/- Adjacent rounds use disjoint pages for BOTH scratch and fault flags.
   A next-round write may overlap this round's gather by other lanes.
   A lane's next write depends on its own gather in program order. -/
namespace Alternating

def page (i : Nat) := i % 2
def writeEpoch (i : Nat) := i
def readEpoch (i : Nat) := i + 1

theorem visible (i : Nat) : writeEpoch i < readEpoch i := by
  unfold writeEpoch readEpoch
  omega

theorem noReuse (i j : Nat) (later : i < j) (same : page i = page j) :
    readEpoch i < writeEpoch j := by
  unfold page at same
  unfold writeEpoch readEpoch
  omega

theorem next (i : Nat) : readEpoch i = writeEpoch (i+1) := rfl

theorem lastRead (n : Nat) (positive : 0 < n) : readEpoch (n-1) = n := by
  unfold readEpoch
  omega

/-- A per-lane dependency still requires nondecreasing epochs.
    Every gather that needs another lane's writes costs one boundary. -/
theorem lowerBound (w r : Nat → Nat) (n : Nat)
    (visibleAt : ∀ i, i ≤ n → w i < r i)
    (localAt : ∀ i, i < n → r i ≤ w (i+1)) :
    n + 1 ≤ r n := by
  induction n with
  | zero => have := visibleAt 0 (by omega); omega
  | succ n ih =>
    have prev := ih (fun i h => visibleAt i (by omega)) (fun i h => localAt i (by omega))
    have nextVisible := visibleAt (n+1) (by omega)
    have dep := localAt n (by omega)
    omega

#print axioms noReuse
#print axioms lowerBound
end Alternating

/- A phase result is the common fault code observed by a tile after the
   barrier. The choice among simultaneous stores is left unconstrained.
   The refinement assumes an inactive tile makes no further stores. -/
namespace Alternating

def publish (p : Nat) (code : UInt32) : UInt32 × UInt32 :=
  if p = 0 then (code, 0) else (0, code)

def flags (i : Nat) : List UInt32 → UInt32 × UInt32
  | [] => (0, 0)
  | c :: rest =>
    if c = 0 then flags (i+1) rest else publish (page i) c

def first : List UInt32 → UInt32
  | [] => 0
  | c :: rest => if c = 0 then first rest else c

theorem firstFault (i : Nat) (codes : List UInt32) :
    ((flags i codes).1 ||| (flags i codes).2) = first codes := by
  induction codes generalizing i with
  | nil => simp [flags, first]
  | cons c cs ih =>
    by_cases h : c = 0
    · simp only [flags, first, ite_eq_left h]
      exact ih (i+1)
    · simp only [flags, first, ite_eq_right h, publish]
      split <;> simp

#print axioms firstFault
end Alternating
