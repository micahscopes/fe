import Std

/- A logical buffer at a cut is indexed by the remaining input digit j and
   completed frequency u. Moving the next input bit to the frequency side
   changes the stride from g to 2*g. -/
namespace Layer

def dest (g i bit : Nat) := (i/g)*(2*g) + i%g + bit*g
def undo (g s : Nat) := (s/(2*g))*g + s%g

theorem digit (g j u : Nat) (hu : u < g) :
    (j*g+u)/g = j ∧ (j*g+u)%g = u := by
  have hg : 0 < g := by omega
  rw [Nat.add_comm, Nat.add_mul_div_right _ _ hg, Nat.div_eq_of_lt hu,
    Nat.add_mul_mod_self_right, Nat.mod_eq_of_lt hu]
  simp

theorem recover (g i bit : Nat) (hg : 0 < g) (hb : bit < 2) :
    undo g (dest g i bit) = i ∧ (dest g i bit / g) % 2 = bit := by
  let u := i%g
  have hu : u < g := Nat.mod_lt _ hg
  have hbit : bit*g + u < 2*g := by
    have : bit = 0 ∨ bit = 1 := by omega
    rcases this with rfl | rfl <;> simp <;> omega
  have split : dest g i bit = (i/g)*(2*g) + (bit*g + u) := by
    unfold dest u
    omega
  have split' : dest g i bit = ((i/g)*2 + bit)*g + u := by
    rw [split, Nat.add_mul, Nat.mul_assoc]
    omega
  have hd := digit (2*g) (i/g) _ hbit
  have ha := digit g (i/g*2 + bit) u hu
  rw [← split] at hd
  rw [← split'] at ha
  unfold undo
  rw [hd.1, ha.2, ha.1, Nat.add_comm _ bit, Nat.add_mul_mod_self_right, Nat.mod_eq_of_lt hb]
  exact ⟨by unfold u; rw [Nat.mul_comm, Nat.add_comm, Nat.mod_add_div], rfl⟩

/-- For any composition with exterior strides h and r, the phase in the
    compact layer is precisely the local phase lifted to the full root. -/
theorem liftPhase (g h r j u inner outer : Nat) (hu : u*h+inner < g)
    (hi : inner < h) (ho : outer < r) :
    let slot := (j*r + outer)*g + (u*h + inner)
    (slot%g/h)*(slot/g/r)*h*r = (u*j)*(h*r) := by
  intro slot
  unfold slot
  rw [(digit _ _ _ hu).2, (digit _ _ _ hu).1,
      (digit _ _ _ hi).1, (digit _ _ _ ho).1, Nat.mul_assoc (u*j)]

end Layer
#print axioms Layer.recover
#print axioms Layer.liftPhase

namespace Layer

/-- A local slot t*w+q at width w is global slot j*(g*w)+q*g+u.
    Moving one bit across the cut commutes with expanding to global slots.
    This is why a fused layer can keep its private results in a local array. -/
theorem fusedStep (g w j q u bit : Nat) (hu : u < g) (hq : q < w) :
    dest (g*w) (j*(g*w)+(q*g+u)) bit =
    j*(g*(2*w)) + ((q+bit*w)*g+u) := by
  have small : q*g+u < g*w := by
    have h := Nat.mul_le_mul_right g hq
    rw [Nat.succ_mul, Nat.mul_comm w g] at h
    omega
  unfold dest
  rw [(digit _ _ _ small).1, (digit _ _ _ small).2, Nat.add_mul]
  rw [show 2*(g*w) = g*(2*w) by ac_rfl, show bit*(g*w) = bit*w*g by ac_rfl]
  omega
end Layer
#print axioms Layer.fusedStep

namespace Layer

/-- A shifted mask extracts a digit without changing its place value. -/
theorem scaledDigit (x a b : Nat) :
    (x &&& (2^(b+a) - 2^a)) = (x % 2^(b+a) / 2^a) * 2^a := by
  have mask : 2^(b+a) - 2^a = (2^b - 1) <<< a := by
    rw [Nat.shiftLeft_eq, Nat.sub_mul, Nat.one_mul, Nat.pow_add]
  have extract : (x &&& ((2^b-1) <<< a)) =
      ((x >>> a) &&& (2^b-1)) <<< a := by
    apply Nat.eq_of_testBit_eq
    intro i
    by_cases h : i ≥ a
    · simp [h, Nat.add_sub_of_le h, Bool.and_comm]
    · simp [h]
  rw [mask, extract, Nat.and_two_pow_sub_one_eq_mod, Nat.shiftLeft_eq,
      Nat.shiftRight_eq_div_pow, Nat.pow_add, Nat.mul_comm (2^b), Nat.mod_mul_right_div_self]

end Layer
#print axioms Layer.scaledDigit

/-- Both masked digits give the original layer phase, at every valid slot. -/
theorem Layer.maskPhase (slot a b c d : Nat)
    (bound : slot / 2^(b+a) < 2^(d+c)) :
    (slot &&& (2^(b+a) - 2^a)) *
        ((slot >>> (b+a)) &&& (2^(d+c) - 2^c)) =
    (slot % 2^(b+a) / 2^a) * (slot / 2^(b+a) / 2^c) * 2^a * 2^c := by
  rw [Nat.shiftRight_eq_div_pow, Layer.scaledDigit, Layer.scaledDigit,
      Nat.mod_eq_of_lt bound]
  ac_rfl
#print axioms Layer.maskPhase

/-- If the transform extent fits in one word, the masked product does too. -/
theorem Layer.maskBound (slot g f h r d : Nat)
    (small : g*f < 2^32) :
    (slot &&& (g-h)) * ((slot >>> d) &&& (f-r)) < 2^32 := by
  have left : (slot &&& (g-h)) ≤ g := Nat.le_trans Nat.and_le_right (Nat.sub_le _ _)
  have right : ((slot >>> d) &&& (f-r)) ≤ f := Nat.le_trans Nat.and_le_right (Nat.sub_le _ _)
  exact Nat.lt_of_le_of_lt (Nat.mul_le_mul left right) small
#print axioms Layer.maskBound

namespace Layer

/-- The fused address formula is insertion of a digit into the base. -/
theorem insertDigit (base start bits k : Nat) :
    ((base >>> start) <<< (start + bits)) +
      ((k &&& (2^bits-1)) <<< start) + (base &&& (2^start-1)) =
    (base / 2^start) * 2^start * 2^bits + k % 2^bits * 2^start + base % 2^start := by
  rw [Nat.shiftRight_eq_div_pow, Nat.shiftLeft_eq, Nat.shiftLeft_eq,
      Nat.and_two_pow_sub_one_eq_mod, Nat.and_two_pow_sub_one_eq_mod,
      Nat.pow_add, Nat.mul_assoc]

theorem digitSlot (i stride start bits k : Nat) :
    let base := i + (k >>> bits) * stride
    ((base >>> start) <<< (start + bits)) +
      ((k &&& (2^bits-1)) <<< start) + (base &&& (2^start-1)) =
    let original := i + k / 2^bits * stride
    (original / 2^start) * 2^start * 2^bits + k % 2^bits * 2^start + original % 2^start := by
  dsimp only
  rw [insertDigit, Nat.shiftRight_eq_div_pow]
end Layer
#print axioms Layer.digitSlot

namespace Layer

/-- A fused pass writes digit k of lane i to this address. -/
def writeSlot (i start bits k : Nat) :=
  ((i >>> start) <<< (start + bits)) +
    ((k &&& (2^bits-1)) <<< start) + (i &&& (2^start-1))

/-- Recover the lane and its local digit from a single destination.
    No enumeration of the array or restriction to a particular radix. -/
theorem decodeWrite (i start bits k : Nat) (hk : k < 2^bits) :
    let s := writeSlot i start bits k
    (s / 2^start / 2^bits) * 2^start + s % 2^start = i ∧
    (s / 2^start) % 2^bits = k := by
  intro s
  have low := Nat.mod_lt i (Nat.two_pow_pos start)
  have split : s = (i / 2^start * 2^bits + k) * 2^start + i % 2^start := by
    unfold s writeSlot
    rw [insertDigit, Nat.mod_eq_of_lt hk, Nat.add_mul, Nat.mul_right_comm (i / 2^start)]
  have a := digit _ (i / 2^start * 2^bits + k) _ low
  have b := digit _ (i / 2^start) _ hk
  rw [split, a.1, a.2, b.1, b.2]
  exact ⟨by rw [Nat.mul_comm, Nat.add_comm, Nat.mod_add_div], rfl⟩

theorem disjointWrites (i j start bits k l : Nat) (hk : k < 2^bits)
    (hl : l < 2^bits) (hne : i ≠ j ∨ k ≠ l) :
    writeSlot i start bits k ≠ writeSlot j start bits l := by
  intro heq
  have a := decodeWrite i start bits k hk
  have b := decodeWrite j start bits l hl
  rw [heq] at a
  exact hne.elim (fun h => h (a.1.symm.trans b.1)) (fun h => h (a.2.symm.trans b.2))
end Layer
#print axioms Layer.disjointWrites

/-- The lane count consists of whole low-digit groups. -/
theorem Layer.writeBound (i start bits k groups : Nat)
    (hi : i < groups * 2^start) (hk : k < 2^bits) :
    Layer.writeSlot i start bits k < groups * 2^start * 2^bits := by
  have p := Nat.two_pow_pos start
  have q := Nat.two_pow_pos bits
  have h := (Nat.div_lt_iff_lt_mul p).mpr hi
  have dec := (Layer.decodeWrite i start bits k hk).1
  have high := congrArg (fun x => x / 2^start) dec
  rw [(Layer.digit _ _ _ (Nat.mod_lt _ p)).1] at high
  rw [← high] at h
  rw [Nat.mul_right_comm groups]
  exact (Nat.div_lt_iff_lt_mul p).mp ((Nat.div_lt_iff_lt_mul q).mp h)
#print axioms Layer.writeBound
