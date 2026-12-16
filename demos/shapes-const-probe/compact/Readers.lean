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

namespace Readers

/-- A port denotes conditions on the time at which one immutable value
    is available. An early reply counts as a snapshot too. -/
inductive Demand where
  | unused
  | snapshot
  | beforeNext

def join : Demand → Demand → Demand
  | .beforeNext, _ | _, .beforeNext => .beforeNext
  | .snapshot, _ | _, .snapshot => .snapshot
  | .unused, .unused => .unused

def accepts (boundary copied : Bool) : Demand → Prop
  | .unused => True
  | .snapshot => boundary = true ∨ copied = true
  | .beforeNext => boundary = true

theorem joinMeaning (a b : Demand) (boundary copied : Bool) :
    accepts boundary copied (join a b) ↔
      accepts boundary copied a ∧ accepts boundary copied b := by
  cases a <;> cases b <;> simp [join, accepts] <;> exact fun h => Or.inl h

/-- The offer of a copy belongs to the implementation. A mandatory
    edge cannot be discharged by offering a cheap copy. -/
def requirement (canCopy : Bool) (cost : Nat) : Demand → Reader
  | .unused => .hidden
  | .snapshot => if canCopy then .copy cost else .mandatory
  | .beforeNext => .mandatory

theorem interior (d : Demand) (canCopy : Bool) (cost : Nat) :
    requirement canCopy cost d ≠ .mandatory ↔ accepts false canCopy d := by
  cases d <;> cases canCopy <;> simp [requirement, accepts]

end Readers
#print axioms Readers.joinMeaning
#print axioms Readers.interior

namespace Readers.Certificate

/- The browser profile consists of 16 layers. Every row lists the prices
   of widths 1, 2, 4 and 7. Zero means unavailable. The independent checker
   includes width four even where Fe pruned it by dominance. -/
structure Profile where
  rows : List (List Nat)
  gap : Nat
  visible : Bool
  tiles : Nat

def widths := [1, 2, 4, 7]

def available (p : Profile) (i w : Nat) : Nat :=
  if i+w > 16 || (p.visible && i == 0 && w != 1) then 0
  else (p.rows[i]?.getD [])[widths.idxOf w]?.getD 0

def cost (p : Profile) (i w : Nat) :=
  available p i w + if i+w == 16 then 0 else p.gap

def edge (p : Profile) (i j c : Nat) :=
  i < 16 ∧ ∃ w ∈ widths, available p i w ≠ 0 ∧ j = i+w ∧ c = cost p i w

def value (v : List Nat) (i : Nat) := v[i]?.getD 0

def lower (p : Profile) (v : List Nat) :=
  (List.range 16).all fun i => widths.all fun w =>
    available p i w == 0 || decide (value v i ≤ cost p i w + value v (i+w))

theorem bound {p : Profile} {v : List Nat} (h : lower p v = true) :
    ∀ i j c, edge p i j c → value v i ≤ c + value v j := by
  intro i j c e
  obtain ⟨hi, w, hw, nz, rfl, rfl⟩ := e
  have hh := List.all_eq_true.mp (List.all_eq_true.mp h i (List.mem_range.mpr hi)) w hw
  simpa [nz] using hh

/-- The eight scalar fields emitted by the Wasm launch entry. -/
def frame (p : Profile) (i w pass : Nat) : List Nat :=
  [i, w, if w == 7 then 1 else 0,
   if w == 7 then 512 / p.tiles else 1024 / 2^w, pass%2, 1-pass%2,
   if w == 7 then 0 else 2^w,
   if i+w == 16 then 2 else if p.visible && i == 0 then 1 else 0]

def valid (p : Profile) (v : List Nat) (i pass : Nat) : List (List Nat) → Bool
  | [] => i == 16
  | row :: rows =>
    let w := row[1]?.getD 0
    decide (i < 16) && widths.contains w && available p i w != 0 &&
      row == frame p i w pass &&
      value v i == cost p i w + value v (i+w) &&
      valid p v (i+w) (pass+1) rows

/-- Each layer displays its containing pass and the entire launch row.
    Expanding a fused launch here never adds another submission. -/
def layerViews (pass : Nat) : List (List Nat) → List (List Nat)
  | [] => []
  | row :: rows =>
    List.replicate (row[1]?.getD 0) (pass :: row) ++ layerViews (pass+1) rows

theorem layerCoverage {p : Profile} {v : List Nat} {i pass : Nat}
    {rows : List (List Nat)} (h : valid p v i pass rows = true) :
    i + (layerViews pass rows).length = 16 := by
  induction rows generalizing i pass with
  | nil => simpa [valid, layerViews] using h
  | cons row rows ih =>
    simp only [valid, Bool.and_eq_true] at h
    rw [layerViews, List.length_append, List.length_replicate, ← Nat.add_assoc]
    exact ih h.2

theorem selected {p : Profile} {v : List Nat} (terminal : value v 16 = 0)
    (rows : List (List Nat)) (i pass : Nat) (h : valid p v i pass rows = true) :
    Path (fun a b c => edge p a b c ∧ value v a = c + value v b) i 16 (value v i) := by
  induction rows generalizing i pass with
  | nil =>
    simp [valid] at h
    subst i
    rw [terminal]
    exact .done 16
  | cons row rows ih =>
    simp only [valid, Bool.and_eq_true, decide_eq_true_eq, List.contains_iff_mem,
      bne_iff_ne, beq_iff_eq] at h
    obtain ⟨⟨⟨⟨⟨hi, hw⟩, nz⟩, _⟩, eq⟩, tail⟩ := h
    rw [eq]
    exact .step ⟨⟨hi, _, hw, nz, rfl, rfl⟩, eq⟩ (ih _ _ tail)

/-- A checked launch trace realizes an optimum under this price table.
    A tied path is allowed. This theorem makes no timing prediction. -/
theorem verified (p : Profile) (v : List Nat) (rows : List (List Nat))
    (lo : lower p v = true) (terminal : value v 16 = 0)
    (ok : valid p v 0 0 rows = true) :
    Path (edge p) 0 16 (value v 0) ∧ ∀ alt, Path (edge p) 0 16 alt → value v 0 ≤ alt :=
  optimal (value v) (bound lo) terminal (selected terminal rows 0 0 ok)

end Readers.Certificate
#print axioms Readers.Certificate.verified

namespace Readers.Certificate

/-- A competing shape needs a lower bound, even without a launch trace. -/
theorem alternative {p : Profile} {v : List Nat} (lo : lower p v = true)
    {i j c : Nat} (terminal : value v j = 0) (path : Path (edge p) i j c) :
    value v i ≤ c := by
  induction path with
  | done i => exact Nat.le_of_eq terminal
  | step h _ ih =>
    exact Nat.le_trans (bound lo _ _ _ h) (Nat.add_le_add_left (ih terminal) _)

end Readers.Certificate

namespace Readers

/-- An observed output can be exposed at the cut or kept in separate
    storage. The capacity counts payload words once per immutable value. -/
inductive Publication where
  | boundary
  | retain (words : Nat)

def serves (route : Publication) (budget : Nat) (d : Demand) : Bool :=
  match route, d with
  | _, .unused => false
  | .boundary, _ => true
  | .retain n, .snapshot => 0 < n && n ≤ budget
  | .retain _, .beforeNext => false

theorem shared (route : Publication) (budget : Nat) (a b : Demand)
    (ha : a ≠ .unused) (hb : b ≠ .unused) :
    serves route budget (join a b) = (serves route budget a && serves route budget b) := by
  cases a <;> cases b <;> cases route <;> simp_all [join, serves]

theorem storage (n budget : Nat) :
    serves (.retain n) budget .snapshot = true ↔ 0 < n ∧ n ≤ budget := by
  simp [serves]

/-- Read the complete first dispatch descriptor. An ordinary publication
    must end at layer one. The separate output is a full vector. -/
def firstServes (row : List Nat) (budget : Nat) (d : Demand) : Bool :=
  match row with
  | [0, 1, _, _, 0, 1, _, 1] => serves .boundary budget d
  | [0, w, 1, _, 0, 1, 0, 4] => w > 1 && serves (.retain 65536) budget d
  | _ => false

end Readers
#print axioms Readers.shared
#print axioms Readers.storage
