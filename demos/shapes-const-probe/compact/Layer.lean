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
