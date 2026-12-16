import Layer

namespace Layer.Owners

/-- Six columns map a physical pair (lane * 2 + register) to the logical
    butterfly whose phase it uses. The inverse is an untrusted witness. -/
structure Plan where
  masks : List Nat
  forward : List (List Nat)
  inverse : List (List Nat)

def applyBits : List Nat → Nat → Nat
  | [], _ => 0
  | b :: bs, i => (if i % 2 = 1 then b else 0) ^^^ applyBits bs (i / 2)

def owner (p : Plan) (d i : Nat) := applyBits (p.forward.getD d []) i
def physical (p : Plan) (d k : Nat) := applyBits (p.inverse.getD d []) k

/-- For each operand j, return the previous physical pair and output port.
    The first step transposes two pairs locally and the last preserves them. -/
def read (p : Plan) (d i j : Nat) : Nat × Nat :=
  let lane := i / 2
  let r := i % 2
  let m := p.masks.getD d 32
  let high := if lane &&& m = 0 then 0 else 1
  if d = 0 then (2*lane+j, r)
  else if d = 6 then (i, j)
  else (2*(if j = high then lane else lane ^^^ m)+r, high)

def validLayout (p : Plan) (d : Nat) : Bool :=
  (List.range 64).all fun i =>
    owner p d i < 64 && physical p d i < 64 &&
    physical p d (owner p d i) == i && owner p d (physical p d i) == i &&
    (d != 0 || owner p d i == i/2 + 32*(i%2))

def validStep (p : Plan) (d : Nat) : Bool :=
  (List.range 64).all fun i => (List.range 2).all fun j =>
    let a := read p d i j
    a.1 < 64 && a.2 < 2 &&
      dest (2^d) (owner p d a.1) a.2 == owner p (d+1) i + 64*j

def valid (p : Plan) : Bool :=
  (List.range 8).all (validLayout p) && (List.range 7).all (validStep p)

theorem layout (p : Plan) (hp : valid p) (d i : Nat) (hd : d ≤ 7) (hi : i < 64) :
    owner p d i < 64 ∧ physical p d i < 64 ∧
    physical p d (owner p d i) = i ∧ owner p d (physical p d i) = i ∧
    (d = 0 → owner p d i = i/2 + 32*(i%2)) := by
  simp only [valid, Bool.and_eq_true] at hp
  have h := List.all_eq_true.mp hp.1 d (List.mem_range.mpr (by omega))
  have a := List.all_eq_true.mp h i (List.mem_range.mpr hi)
  simp only [Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq, Bool.or_eq_true,
    bne_iff_ne] at a
  exact ⟨a.1.1.1.1, a.1.1.1.2, a.1.1.2, a.1.2, fun e => a.2.resolve_left (fun h => h e)⟩

theorem route (p : Plan) (hp : valid p) (d i j : Nat)
    (hd : d < 7) (hi : i < 64) (hj : j < 2) :
    let a := read p d i j
    a.1 < 64 ∧ a.2 < 2 ∧ dest (2^d) (owner p d a.1) a.2 = owner p (d+1) i + 64*j := by
  simp only [valid, Bool.and_eq_true] at hp
  have h := List.all_eq_true.mp hp.2 d (List.mem_range.mpr hd)
  have b := List.all_eq_true.mp h i (List.mem_range.mpr hi)
  have c := List.all_eq_true.mp b j (List.mem_range.mpr hj)
  simp only [Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at c
  exact ⟨c.1.1, c.1.2, c.2⟩

/-- Execution has four live words per lane. A butterfly may depend on
    the logical input position and on the order of both arguments. -/
def run {α : Type} (p : Plan) (f : Butterfly α) (input : Nat → α) (r start t : Nat) :
    Nat → Nat → Nat → α
  | 0 => fun i j => input (r + (i/2 + 32*(i%2) + 64*j) * (t*2^start))
  | d+1 =>
    let prev := run p f input r start t d
    fun i j =>
      let a := read p d i j
      f d (embed r (owner p d a.1) start d t) (prev a.1 0) (prev a.1 1) a.2

theorem atCut {α : Type} (p : Plan) (hp : valid p) (f : Butterfly α) (input : Nat → α)
    (r start t d i j : Nat) (hd : d ≤ 7) (hi : i < 64) (hj : j < 2) :
    run p f input r start t d i j =
      tiled f input r start t 64 d (owner p d i + 64*j) := by
  induction d generalizing i j with
  | zero =>
    rw [run, tiled, (layout p hp 0 i hd hi).2.2.2.2 rfl]
  | succ d ih =>
    obtain ⟨ha, hb, he⟩ := route p hp d i j hd hi hj
    rw [run, tiled, ← he]
    dsimp only
    rw [gathersPair _ _ _ _ hb]
    simp only [ih _ _ (by omega) ha (by decide : 0 < 2),
      ih _ _ (by omega) ha (by decide : 1 < 2), Nat.mul_zero, Nat.add_zero, Nat.mul_one]

theorem result {α : Type} (p : Plan) (hp : valid p) (f : Butterfly α) (input : Nat → α)
    (r start t k j : Nat) (hk : k < 64) (hj : j < 2) :
    run p f input r start t 7 (physical p 7 k) j =
      whole f input start (64*(t*2^start)) 7 (writeSlot r start 7 (k+64*j)) := by
  have h := layout p hp 7 k (by decide) hk
  rw [atCut p hp _ _ _ _ _ _ _ _ (by decide) h.2.1 hj, h.2.2.2.1]
  exact tileResult f input r start t 6 _ (by change k + 64*j < 128; omega)

end Layer.Owners
