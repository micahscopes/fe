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

namespace Layer

/- The browser exposes one butterfly by global index i. Its region is the
   workgroup (or private invocation) and its local index is the lane (or
   register butterfly). At a cut let g = 2^start and w = 2^step. There
   are t*g regions. The complete region size does not enter the inverse. -/
def region (i g w t : Nat) := (i / (g*w) * g) % (t*g) + i%g
def lane (i g w t : Nat) := i / (g*w) / t * w + (i/g) % w

def embed (r k start step t : Nat) :=
  writeSlot (r + k / 2^step * (t * 2^start)) start step k

theorem regionBase (i g w t : Nat) (hw : 0 < w) :
    region i g w t + lane i g w t / w * (t*g) =
    i / (g*w) * g + i%g := by
  unfold region lane
  rw [(digit w _ _ (Nat.mod_lt _ hw)).1, Nat.mul_mod_mul_right]
  rw [← Nat.mul_assoc, Nat.mul_comm (i / (g*w) / t) t]
  rw [Nat.add_right_comm, ← Nat.add_mul, Nat.mod_add_div]

/-- Every displayed position re-embeds at the global address the viewer
    selected. This statement is independent of the field and of fusion. -/
theorem graphToKernel (i start step t : Nat) :
    embed (region i (2^start) (2^step) t) (lane i (2^start) (2^step) t)
      start step t = i := by
  have hg := Nat.two_pow_pos start
  have hw := Nat.two_pow_pos step
  unfold embed writeSlot
  rw [regionBase _ _ _ _ hw, insertDigit]
  rw [(digit _ _ _ (Nat.mod_lt i hg)).1, (digit _ _ _ (Nat.mod_lt i hg)).2]
  unfold lane
  rw [(digit _ _ _ (Nat.mod_lt _ hw)).2, ← Nat.div_div_eq_div_mul]
  rw [Nat.mul_right_comm, ← Nat.add_mul, Nat.mul_comm (i / 2^start / 2^step),
      Nat.div_add_mod, Nat.mul_comm, Nat.div_add_mod]

/-- The inverse direction identifies the actual producer from either the
    input slot or an intermediate slot. -/
theorem kernelToGraph (r k start step t : Nat) (hr : r < t * 2^start) :
    let i := embed r k start step t
    region i (2^start) (2^step) t = r ∧ lane i (2^start) (2^step) t = k := by
  intro i
  let base := r + k / 2^step * (t * 2^start)
  have hg := Nat.two_pow_pos start
  have hw := Nat.two_pow_pos step
  have rewriteSlot : i = writeSlot base start step (k % 2^step) := by
    unfold i embed base writeSlot
    rw [insertDigit, insertDigit, Nat.mod_mod]
  have decode := decodeWrite base start step (k % 2^step) (Nat.mod_lt _ hw)
  rw [← rewriteSlot] at decode
  have h := decode.1
  rw [Nat.div_div_eq_div_mul] at h
  have rem := congrArg (· % (t*2^start)) h
  have quot := congrArg (· / (t*2^start)) h
  have baseEq : base = k / 2^step * (t*2^start) + r := Nat.add_comm _ _
  rw [baseEq, (digit _ _ _ hr).2] at rem
  rw [baseEq, (digit _ _ _ hr).1, Nat.mul_comm t, ← Nat.div_div_eq_div_mul,
      (digit _ _ _ (Nat.mod_lt i hg)).1] at quot
  constructor
  · unfold region
    rw [← rem, Nat.mul_mod_mul_right, Nat.mul_comm t, Nat.mod_mul,
        (digit _ _ _ (Nat.mod_lt i hg)).1, (digit _ _ _ (Nat.mod_lt i hg)).2]
    ac_rfl
  · unfold lane
    rw [quot, decode.2, Nat.mul_comm, Nat.div_add_mod]

end Layer
#print axioms Layer.graphToKernel
#print axioms Layer.kernelToGraph

namespace Layer

theorem graphBounds (i g w t lanes : Nat) (hg : 0 < g) (hw : 0 < w)
    (hi : i < t*g*(lanes*w)) :
    region i g w t < t*g ∧ lane i g w t < lanes*w := by
  have ht : 0 < t := Nat.pos_of_ne_zero (by intro h; simp [h] at hi)
  have small (a b c : Nat) (ha : a < b) (hc : c < g) : a*g+c < b*g := by
    have h := Nat.mul_le_mul_right g ha
    rw [Nat.succ_mul] at h
    omega
  constructor
  · unfold region
    rw [Nat.mul_mod_mul_right]
    exact small _ _ _ (Nat.mod_lt _ ht) (Nat.mod_lt _ hg)
  · have h : i / (g*w) / t < lanes := by
      rw [Nat.div_lt_iff_lt_mul ht, Nat.div_lt_iff_lt_mul (Nat.mul_pos hg hw)]
      rwa [show lanes*t*(g*w) = t*g*(lanes*w) by ac_rfl]
    unfold lane
    have mul := Nat.mul_le_mul_right w h
    rw [Nat.succ_mul] at mul
    have := Nat.mod_lt (i/g) hw
    omega

/-- The precise shift, mask and OR expression in exchange::source_word. -/
def sourceWord (step slot : Nat) :=
  (((slot >>> (step+1)) <<< step) ||| (slot &&& (2^step-1))) * 2 +
    ((slot >>> step) &&& 1)

theorem sourceDecode (step slot : Nat) :
    sourceWord step slot = undo (2^step) slot * 2 + (slot / 2^step) % 2 := by
  have h : ∀ x : Nat, x &&& 1 = x % 2 :=
    fun x => Nat.and_two_pow_sub_one_eq_mod x 1
  unfold sourceWord undo
  rw [h, Nat.shiftRight_eq_div_pow, Nat.shiftRight_eq_div_pow, Nat.shiftLeft_eq,
      Nat.and_two_pow_sub_one_eq_mod, Nat.pow_succ, Nat.mul_comm (2^step) 2,
      Nat.mul_comm (slot / (2 * 2^step)),
      ← Nat.two_pow_add_eq_or_of_lt (Nat.mod_lt _ (Nat.two_pow_pos step))]

theorem sourceRecoversWriter (step producer port : Nat) (hb : port < 2) :
    sourceWord step (dest (2^step) producer port) = producer*2+port := by
  have h := recover _ producer port (Nat.two_pow_pos step) hb
  rw [sourceDecode, h.1, h.2]

/-- A snapshot stores each ordered pair at two consecutive words. Reading
    back via the shifted route returns the requested value for arbitrary
    element types and arbitrary producers. -/
def snapshot {α : Type} (pairs : Nat → Nat → α) (addr : Nat) :=
  pairs (addr / 2) (addr % 2)

theorem gathersPair {α : Type} (pairs : Nat → Nat → α)
    (step producer port : Nat) (hb : port < 2) :
    snapshot pairs (sourceWord step (dest (2^step) producer port)) =
      pairs producer port := by
  unfold snapshot
  rw [sourceRecoversWriter _ _ _ hb, (digit _ _ _ hb).1, (digit _ _ _ hb).2]

/-- No two distinct output ports can select the same writer by mistake. -/
theorem separatesPorts (step a b x y : Nat) (hx : x < 2) (hy : y < 2)
    (different : a ≠ b ∨ x ≠ y) :
    sourceWord step (dest (2^step) a x) ≠ sourceWord step (dest (2^step) b y) := by
  rw [sourceRecoversWriter _ _ _ hx, sourceRecoversWriter _ _ _ hy]
  omega
end Layer
#print axioms Layer.graphBounds
#print axioms Layer.gathersPair
#print axioms Layer.separatesPorts

namespace Layer

theorem destUndo (g s : Nat) (hg : 0 < g) :
    dest g (undo g s) (s/g%2) = s := by
  unfold dest undo
  rw [(digit _ _ _ (Nat.mod_lt s hg)).1, (digit _ _ _ (Nat.mod_lt s hg)).2]
  rw [Nat.mul_comm 2 g, ← Nat.div_div_eq_div_mul, Nat.mul_comm g 2,
      ← Nat.mul_assoc, Nat.add_right_comm, ← Nat.add_mul,
      Nat.mul_comm (s/g/2) 2, Nat.div_add_mod, Nat.mul_comm, Nat.div_add_mod]

theorem scratchBound (step groups s : Nat) (hs : s < groups * (2*2^step)) :
    sourceWord step s < groups * 2^step * 2 := by
  have h := (Nat.div_lt_iff_lt_mul (Nat.mul_pos (by decide : 0 < 2)
    (Nat.two_pow_pos step))).mpr hs
  have b := Nat.mul_le_mul_right (2^step) h
  rw [Nat.succ_mul] at b
  have := Nat.mod_lt s (Nat.two_pow_pos step)
  rw [sourceDecode]
  unfold undo
  omega

/-- Inserting one output bit locally, then moving to the next cut, is
    exactly the global destination of the original global butterfly. -/
theorem embedStep (r k start step t port : Nat) (hb : port < 2) :
    embed r (dest (2^step) k port) start (step+1) t =
      dest (2^start * 2^step) (embed r k start step t) port := by
  let g := 2^start
  let w := 2^step
  let base := r + k/w*(t*g)
  have hg : 0 < g := Nat.two_pow_pos start
  have hw : 0 < w := Nat.two_pow_pos step
  have hq := Nat.mod_lt k hw
  have hu := Nat.mod_lt base hg
  have small : k%w + port*w < 2*w := by
    rcases (show port = 0 ∨ port = 1 by omega) with rfl | rfl <;> simp <;> omega
  have split : dest w k port = (k/w)*(2*w)+(k%w+port*w) := by
    unfold dest
    omega
  have output := digit (2*w) (k/w) _ small
  rw [← split] at output
  unfold embed writeSlot
  rw [insertDigit, insertDigit, Nat.pow_succ, Nat.mul_comm (2^step) 2]
  change ((r + dest w k port / (2*w) * (t*g)) / g * g * (2*w) +
    dest w k port % (2*w)*g + (r + dest w k port / (2*w) * (t*g)) % g) =
    dest (g*w) (base/g*g*w + k%w*g + base%g) port
  rw [output.1, output.2, Nat.mul_assoc (base/g) g w,
      Nat.add_assoc _ (k%w*g), fusedStep _ _ _ _ _ _ hu hq]
  change base/g*g*(2*w) + (k%w+port*w)*g + base%g = _
  rw [Nat.mul_assoc, Nat.add_assoc]

/-- For any pure butterfly family indexed by global slot, one completed
    local producer snapshot gives exactly the same observation as the
    unfused stage, at every slot. No algebra of field values is assumed. -/
theorem gatherGlobal {α : Type} (f : Nat → Nat → α) (r start step t s : Nat) :
    let g := 2^start * 2^step
    let destSlot := embed r s start (step+1) t
    snapshot (fun k port => f (embed r k start step t) port) (sourceWord step s) =
      f (undo g destSlot) (destSlot/g%2) := by
  intro g destSlot
  let k := undo (2^step) s
  let port := s / 2^step % 2
  have hb : port < 2 := Nat.mod_lt _ (by decide)
  have split : dest (2^step) k port = s := destUndo _ _ (Nat.two_pow_pos step)
  have h := embedStep r k start step t port hb
  rw [split] at h
  have hr := recover g (embed r k start step t) port
    (Nat.mul_pos (Nat.two_pow_pos start) (Nat.two_pow_pos step)) hb
  have eq : destSlot = dest g (embed r k start step t) port := h
  rw [eq, hr.1, hr.2]
  exact split ▸ gathersPair (fun j b => f (embed r j start step t) b) step k port hb

end Layer
#print axioms Layer.scratchBound
#print axioms Layer.embedStep
#print axioms Layer.gatherGlobal

namespace Layer

/-- Moving from the lower to the upper operand inside a region always
    crosses exactly half the global buffer, even after previous rounds. -/
theorem embedUpper (r k start step t half : Nat) (h : 2^step ∣ half) :
    embed r (k+half) start step t =
      embed r k start step t + half * (t * 2^start) := by
  obtain ⟨m, rfl⟩ := h
  have hg := Nat.two_pow_pos start
  have hw := Nat.two_pow_pos step
  let g := 2^start
  let w := 2^step
  let base := r + k / w * (t*g)
  have baseEq : r + (k + w*m)/w * (t*g) = base + m*t*g := by
    rw [Nat.mul_comm w m, Nat.add_mul_div_right _ _ hw, Nat.add_mul, ← Nat.mul_assoc m,
        ← Nat.add_assoc]
  unfold embed writeSlot
  rw [insertDigit, insertDigit, baseEq, Nat.add_mul_div_right _ _ hg,
      Nat.add_mul_mod_self_right, Nat.mul_comm (2^step) m, Nat.add_mul_mod_self_right,
      Nat.add_mul, Nat.add_mul]
  have rearrange : m*t*2^start*2^step = m*2^step*(t*2^start) := by ac_rfl
  rw [rearrange]
  unfold base g w
  omega

/-- step, global lower input index, lower value, upper value, output bit.
    Thus the function can depend on both the stage and the global phase. -/
abbrev Butterfly (α : Type) := Nat → Nat → α → α → Nat → α

def whole {α : Type} (f : Butterfly α) (input : Nat → α) (start distance : Nat) :
    Nat → Nat → α
  | 0 => input
  | step+1 =>
    let prev := whole f input start distance step
    let g := 2^start * 2^step
    fun s =>
      let i := undo g s
      f step i (prev i) (prev (i+distance)) (s/g%2)

def tiled {α : Type} (f : Butterfly α) (input : Nat → α) (r start t half : Nat) :
    Nat → Nat → α
  | 0 => fun k => input (r + k * (t*2^start))
  | step+1 =>
    let prev := tiled f input r start t half step
    let pairs := fun k => f step (embed r k start step t) (prev k) (prev (k+half))
    fun s => snapshot pairs (sourceWord step s)

/-- Pointwise correspondence at every cut. Non-final cuts can also be
    examined by a reader. This is a value law, not permission to erase a
    promised publication or to bypass a device fault. -/
theorem tileAtCut {α : Type} (f : Butterfly α) (input : Nat → α)
    (r start t depth steps : Nat) (h : steps ≤ depth+1) (k : Nat) :
    tiled f input r start t (2^depth) steps k =
      whole f input start (2^depth * (t*2^start)) steps (embed r k start steps t) := by
  induction steps generalizing k with
  | zero =>
    rw [tiled, whole, embed, writeSlot, insertDigit]
    simp only [Nat.pow_zero, Nat.div_one,
      Nat.mod_one, Nat.zero_mul, Nat.add_zero, Nat.mul_one]
    rw [Nat.mul_comm (_ / _), Nat.div_add_mod]
  | succ step ih =>
    have le : step ≤ depth := by omega
    have divides : 2^step ∣ 2^depth := Nat.pow_dvd_pow 2 le
    let prev := whole f input start (2^depth * (t*2^start)) step
    let globalPair := fun i => f step i (prev i) (prev (i + 2^depth * (t*2^start)))
    have pairs : (fun j => f step (embed r j start step t)
        (tiled f input r start t (2^depth) step j)
        (tiled f input r start t (2^depth) step (j + 2^depth))) =
        (fun j => globalPair (embed r j start step t)) := by
      funext j
      rw [ih (by omega), ih (by omega), embedUpper _ _ _ _ _ _ divides]
    rw [tiled, pairs]
    exact gatherGlobal globalPair r start step t k

/-- The last local digit is exactly the position written to the output
    buffer. Depth 6 gives the 64-lane, 128-word implementation. -/
theorem tileResult {α : Type} (f : Butterfly α) (input : Nat → α)
    (r start t depth k : Nat) (hk : k < 2^(depth+1)) :
    tiled f input r start t (2^depth) (depth+1) k =
      whole f input start (2^depth * (t*2^start)) (depth+1) (writeSlot r start (depth+1) k) := by
  rw [tileAtCut _ _ _ _ _ _ _ (Nat.le_refl _) k]
  simp only [embed, Nat.div_eq_of_lt hk, Nat.zero_mul, Nat.add_zero]

end Layer
#print axioms Layer.embedUpper
#print axioms Layer.tileAtCut
#print axioms Layer.tileResult

namespace Layer

/-- Following a result gives a consumer and one of its two input ports.
    Following that input recovers the original producer and output port. -/
theorem followResult (g groups i bit : Nat) (hg : 0 < g)
    (hi : i < groups*g) (hb : bit < 2) :
    let half := groups*g
    let slot := dest g i bit
    let consumer := slot%half
    let port := slot/half
    let source := consumer + port*half
    consumer < half ∧ port < 2 ∧ undo g source = i ∧ source/g%2 = bit := by
  intro half slot consumer port source
  have hh : 0 < half := Nat.lt_of_le_of_lt (Nat.zero_le _) hi
  have small : i%g + bit*g < 2*g := by
    have r := Nat.mod_lt i hg
    rcases (show bit = 0 ∨ bit = 1 by omega) with rfl | rfl <;> simp <;> omega
  have lim := (Nat.div_lt_iff_lt_mul hg).mpr hi
  have bound := Nat.mul_le_mul_right (2*g) lim
  rw [Nat.succ_mul, show groups * (2*g) = 2*(groups*g) by ac_rfl] at bound
  have hs : slot < 2*half := by unfold slot half dest; omega
  have same : source = slot := by
    unfold source consumer port
    rw [Nat.mul_comm, Nat.mod_add_div]
  rw [same]
  exact ⟨Nat.mod_lt _ hh, (Nat.div_lt_iff_lt_mul hh).mpr hs, recover g i bit hg hb⟩

/-- The reverse journey also retains the input port, including when
    the chosen result crosses the midpoint of the array. -/
theorem followInput (g half i port : Nat) (hg : 0 < g)
    (hi : i < half) (hp : port < 2) :
    let slot := i + port*half
    let result := dest g (undo g slot) (slot/g%2)
    result%half = i ∧ result/half = port ∧ slot < 2*half := by
  intro slot result
  unfold result
  rw [destUndo _ _ hg]
  have parts := digit half port i hi
  unfold slot
  rw [Nat.add_comm i]
  exact ⟨parts.2, parts.1, (Nat.div_lt_iff_lt_mul (by omega : 0 < half)).mp (by rw [parts.1]; exact hp)⟩
end Layer
#print axioms Layer.followResult
#print axioms Layer.followInput
