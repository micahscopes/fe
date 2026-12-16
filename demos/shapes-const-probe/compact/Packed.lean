import Layer

namespace Layer.Packed

def mask (d low high : Nat) := low ||| (high <<< d)

theorem split (d low high slot : Nat) (h : low < 2^d) :
    let filtered := slot &&& mask d low high
    (filtered &&& (2^d-1)) = slot &&& low ∧
    (filtered >>> d) = (slot >>> d) &&& high := by
  intro filtered
  have upper : mask d low high = high * 2^d + low := by
    unfold mask
    rw [Nat.or_comm, ← Nat.shiftLeft_add_eq_or_of_lt h, Nat.shiftLeft_eq]
  have parts := digit (2^d) high low h
  constructor
  · unfold filtered
    rw [Nat.and_assoc, Nat.and_two_pow_sub_one_eq_mod, upper, parts.2]
  · unfold filtered
    rw [Nat.shiftRight_and_distrib, upper, Nat.shiftRight_eq_div_pow (high*2^d+low), parts.1]

def pair (d top m slot : Nat) :=
  let filtered := slot &&& m
  let u := filtered &&& (2^d-1)
  let partner := filtered ||| (m &&& 2^top)
  (u * (filtered >>> d), u * (partner >>> d))

def reference (g h r slot : Nat) := (slot % g / h) * (slot / g / r) * h * r

theorem both (a b c e top slot : Nat) (hd : b+a ≤ top)
    (hs : slot < 2^top) (extent : b+a+(e+c) = top+1) :
    let d := b+a
    let g := 2^d
    let h := 2^a
    let r := 2^c
    let m := mask d (g-h) (2^(e+c)-r)
    pair d top m slot =
      (reference g h r slot, reference g h r (slot+2^top)) := by
  intro d g h r m
  have hl : g-h < 2^d := by unfold g h; have := Nat.two_pow_pos a; have := Nat.two_pow_pos d; omega
  have far : 2^top % g = 0 := Nat.mod_eq_zero_of_dvd (Nat.pow_dvd_pow 2 hd)
  have same : (slot + 2^top) &&& (g-h) = slot &&& (g-h) := by
    unfold g d h
    rw [scaledDigit, scaledDigit, Nat.add_mod, far, Nat.add_zero, Nat.mod_mod]
  have parts := split d (g-h) (2^(e+c)-r) slot hl
  have parts' := split d (g-h) (2^(e+c)-r) (slot+2^top) hl
  have limit : 2^(e+c) * 2^d = 2^top + 2^top := by
    rw [Nat.mul_comm, ← Nat.pow_add, extent, Nat.pow_succ]; omega
  have bound (s : Nat) (lt : s < 2^top + 2^top) : s / 2^d < 2^(e+c) :=
    (Nat.div_lt_iff_lt_mul (Nat.two_pow_pos d)).mpr (by rwa [limit])
  have partner : (slot &&& m ||| m &&& 2^top) = (slot+2^top) &&& m := by
    rw [← Nat.or_two_pow_eq_add_of_lt hs, Nat.and_comm _ m, Nat.and_comm (slot ||| _) m,
        Nat.and_or_distrib_left]
  unfold pair reference
  dsimp only
  rw [partner, parts.1, parts.2, parts'.2]
  exact Prod.ext (maskPhase slot a b c e (bound slot (by omega)))
    (by rw [← same]; exact maskPhase _ a b c e (bound _ (by omega)))

/-- The word complement of the bottom n bits, on an input fitting w bits. -/
def upper (w x n : Nat) := x &&& (2^w - 2^n)

theorem upper_eq (w x n : Nat) (hw : x < 2^w) (hn : n ≤ w) :
    upper w x n = x >>> n <<< n := by
  unfold upper
  have h := scaledDigit x n (w-n)
  rw [Nat.sub_add_cancel hn, Nat.mod_eq_of_lt hw] at h
  rw [h, Nat.shiftLeft_eq, Nat.shiftRight_eq_div_pow]

def address (w p r s j k : Nat) :=
  (r &&& (2^s-1) ||| (upper w r s <<< j)) |||
  (((k &&& (2^j-1)) <<< s) ||| (upper w k j <<< p))

theorem write_or (x s j k : Nat) :
    writeSlot x s j k = ((x >>> s <<< (s+j)) |||
        ((k &&& (2^j-1)) <<< s)) ||| (x &&& (2^s-1)) := by
  have hk : (k &&& (2^j-1)) < 2^j := by
    rw [Nat.and_two_pow_sub_one_eq_mod]; exact Nat.mod_lt _ (Nat.two_pow_pos _)
  have hx : (x &&& (2^s-1)) < 2^s := by
    rw [Nat.and_two_pow_sub_one_eq_mod]; exact Nat.mod_lt _ (Nat.two_pow_pos _)
  unfold writeSlot
  rw [Nat.add_comm s j, Nat.shiftLeft_add, ← Nat.shiftLeft_or_distrib,
    ← Nat.shiftLeft_add_eq_or_of_lt hk, ← Nat.shiftLeft_add_eq_or_of_lt hx]
  simp only [Nat.shiftLeft_eq, Nat.add_mul]

theorem address_eq (w s t j r k : Nat) (hr : r < 2^(s+t))
    (hw : s+t ≤ w) (hk : k < 2^w) (hj : j ≤ w) :
    address w (s+t) r s j k = embed r k s j (2^t) := by
  have small : r < 2^w := Nat.lt_of_lt_of_le hr (Nat.pow_le_pow_right (by decide) hw)
  let x := k >>> j
  have base : r + k / 2^j * (2^t * 2^s) = (x <<< (s+t)) ||| r := by
    rw [← Nat.shiftLeft_add_eq_or_of_lt hr, Nat.shiftLeft_eq, Nat.pow_add,
        Nat.mul_comm (2^s), Nat.add_comm]
    unfold x
    rw [Nat.shiftRight_eq_div_pow]
  have top : (x <<< (s+t)) >>> s = x <<< t := by
    rw [Nat.add_comm, Nat.shiftLeft_add, Nat.shiftRight_eq_div_pow,
      Nat.shiftLeft_eq (x <<< t), Nat.mul_div_cancel _ (Nat.two_pow_pos _)]
  have bottom : ((x <<< (s+t)) ||| r) &&& (2^s-1) = r &&& (2^s-1) := by
    rw [← Nat.shiftLeft_add_eq_or_of_lt hr, Nat.and_two_pow_sub_one_eq_mod,
        Nat.and_two_pow_sub_one_eq_mod, Nat.shiftLeft_eq, Nat.pow_add, Nat.mul_comm (2^s),
        ← Nat.mul_assoc, Nat.add_comm, Nat.add_mul_mod_self_right]
  unfold address embed
  rw [base, write_or, bottom, Nat.shiftRight_or_distrib, top, Nat.shiftLeft_or_distrib,
    upper_eq _ _ _ small (by omega), upper_eq _ _ _ hk hj]
  change _ = (((k >>> j <<< t) <<< (s+j) ||| _) ||| _) ||| _
  rw [← Nat.shiftLeft_add, ← Nat.shiftLeft_add, ← Nat.shiftLeft_add,
    show t+(s+j) = j+(s+t) by omega]
  ac_rfl

theorem lower (r k s t j : Nat) (hr : r < 2^(s+t)) (hk : k < 64) (hj : j ≤ 6) :
    embed r k s j (2^t) < 2^(s+t+6) := by
  let base := r + k / 2^j * (2^t * 2^s)
  have hk' : k / 2^j < 2^(6-j) := by
    rw [Nat.div_lt_iff_lt_mul (Nat.two_pow_pos _), ← Nat.pow_add, Nat.sub_add_cancel hj]
    exact hk
  have hb : base < (2^(6-j)*2^t) * 2^s := by
    rw [Nat.mul_assoc]
    have h := Nat.mul_le_mul_right (2^t*2^s) hk'
    rw [Nat.succ_mul] at h
    rw [Nat.pow_add, Nat.mul_comm] at hr
    unfold base
    omega
  have h := writeBound base s j (k%2^j) (2^(6-j)*2^t) hb (Nat.mod_lt _ (Nat.two_pow_pos _))
  rw [← Nat.pow_add, ← Nat.pow_add, ← Nat.pow_add,
      show 6-j+t+s+j = s+t+6 by omega] at h
  change writeSlot base s j k < _
  unfold writeSlot at *
  simp only [Nat.and_two_pow_sub_one_eq_mod, Nat.mod_mod] at h ⊢
  exact h

theorem fits (a b c e slot : Nat) (extent : b+a+(e+c) < 32)
    (hs : slot < 2^(b+a+(e+c))) :
    reference (2^(b+a)) (2^a) (2^c) slot < 2^32 := by
  have ht : slot / 2^(b+a) < 2^(e+c) := by
    rw [Nat.div_lt_iff_lt_mul (Nat.two_pow_pos _), Nat.mul_comm, ← Nat.pow_add]
    exact hs
  unfold reference
  rw [← maskPhase slot a b c e ht]
  apply maskBound
  rw [← Nat.pow_add]
  exact Nat.pow_lt_pow_right (by decide) extent

/-- A = before bits, B = left child depth, C = after bits and E = right
    child depth. The group has s+t bits and each lane owns two values.
    The reduction modulo 2^32 models the two wrapping multiplications. -/
theorem workgroup (r k s t j a b c e : Nat)
    (hr : r < 2^(s+t)) (hk : k < 64) (hj : j ≤ 6) (hw : s+t+7 < 32)
    (cut : b+a = s+j) (extent : b+a+(e+c) = s+t+7) :
    let pos := address 32 (s+t) r s j k
    let m := mask (b+a) (2^(b+a)-2^a) (2^(e+c)-2^c)
    let z := pair (b+a) (s+t+6) m pos
    let phase := reference (2^(b+a)) (2^a) (2^c)
    (z.1 % 2^32, z.2 % 2^32) =
      (phase (embed r k s j (2^t)), phase (embed r (k+64) s j (2^t))) := by
  dsimp only
  have lo := lower r k s t j hr hk hj
  have upperSlot := embedUpper r k s j (2^t) 64 (Nat.pow_dvd_pow 2 hj)
  rw [show 64 * (2^t * 2^s) = 2^(s+t+6) by
        rw [Nat.pow_add, Nat.pow_add]; change 2^6 * _ = _; ac_rfl] at upperSlot
  have hi : embed r k s j (2^t) + 2^(s+t+6) < 2^(b+a+(e+c)) := by
    rw [extent, show s+t+7 = s+t+6+1 by omega, Nat.pow_succ 2 (s+t+6)]; omega
  rw [address_eq _ _ _ _ _ _ hr (by omega) (by omega) (by omega), upperSlot,
      both a b c e _ _ (by omega) lo (by omega)]
  exact Prod.ext (Nat.mod_eq_of_lt (fits a b c e (embed r k s j (2^t)) (by omega) (Nat.lt_of_le_of_lt (Nat.le_add_right _ _) hi)))
    (Nat.mod_eq_of_lt (fits a b c e _ (by omega) hi))

end Layer.Packed
#print axioms Layer.Packed.workgroup
#print axioms Layer.Packed.address_eq
#print axioms Layer.Packed.both

namespace Layer.Packed

/-- Build an independent tree from Pair leaves. A cut belongs to the
    smallest enclosing composition joining its two adjacent leaves. -/
inductive Shape where
  | leaf
  | join (l r : Shape)

def Shape.depth : Shape → Nat
  | .leaf => 1
  | .join l r => l.depth + r.depth

def Shape.split : Shape → Nat → Nat × Nat
  | .leaf, _ => (0, 0)
  | .join l r, d =>
    if d < l.depth then l.split d
    else if d = l.depth then (l.depth, r.depth)
    else r.split (d - l.depth)

def bush : Nat → Shape
  | 0 => .leaf
  | n+1 => .join (bush n) (bush n)

def chain (left : Bool) : Nat → Shape
  | 0 => .leaf
  | n+1 => if left then .join (chain left n) .leaf else .join .leaf (chain left n)

def Shape.widths (tree : Shape) (d : Nat) : Nat × Nat :=
  if d = 0 then (0, tree.depth) else tree.split d

def Shape.word (tree : Shape) (d : Nat) : Nat :=
  let (b,e) := tree.widths d
  mask d (2^d - 2^(d-b)) (2^(tree.depth-d) - 2^(tree.depth-d-e))

def check (tree : Shape) (words : List Nat) : Bool :=
  words.length == tree.depth && (List.range tree.depth).all fun d =>
    let (b,e) := tree.widths d
    b ≤ d && e ≤ tree.depth-d && words[d]? == some (tree.word d)

theorem emitted (tree : Shape) (words : List Nat) (ok : check tree words = true)
    (r k s t j : Nat) (hr : r < 2^(s+t)) (hk : k < 64) (hj : j ≤ 6)
    (extent : tree.depth = s+t+7) (hw : tree.depth < 32) :
    let d := s+j
    let pos := address 32 (s+t) r s j k
    let z := pair d (s+t+6) (words[d]?.getD 0) pos
    let phase := reference (2^d) (2^(d-(tree.widths d).1)) (2^(tree.depth-d-(tree.widths d).2))
    (z.1 % 2^32, z.2 % 2^32) =
      (phase (embed r k s j (2^t)), phase (embed r (k+64) s j (2^t))) := by
  have hd : s+j < tree.depth := by omega
  simp only [check, Bool.and_eq_true, List.all_eq_true] at ok
  have part := ok.2 (s+j) (List.mem_range.mpr hd)
  simp only [decide_eq_true_eq, beq_iff_eq] at part
  let b := (tree.widths (s+j)).1
  let e := (tree.widths (s+j)).2
  have hb : b ≤ s+j := part.1.1
  have he : e ≤ tree.depth-(s+j) := part.1.2
  have cut : b + (s+j-b) = s+j := by omega
  have lemma' := workgroup r k s t j (s+j-b) b (tree.depth-(s+j)-e) e hr hk hj
    (by omega) cut (by omega)
  dsimp only at lemma' ⊢
  rw [cut, show e + (tree.depth-(s+j)-e) = tree.depth-(s+j) by omega] at lemma'
  rw [part.2]
  exact lemma'

end Layer.Packed
#print axioms Layer.Packed.emitted
