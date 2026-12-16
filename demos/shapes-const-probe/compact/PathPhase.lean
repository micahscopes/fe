import Layer
import Square

namespace PathPhase

/-- A consecutive digit interval in its original place values. -/
def part (x a n : Nat) := x % (a*n) / a * a

theorem telescope (x a n : Nat) : x%a + part x a n = x%(a*n) := by
  have h := Nat.mod_add_div (x%(a*n)) a
  rw [Nat.mod_mul_right_mod, Nat.mul_comm a] at h
  exact h

theorem split (x a l r : Nat) :
    part x a (l*r) = part x a l + part x (a*l) r := by
  have s := telescope x a (l*r)
  rw [← Nat.mul_assoc] at s
  have := telescope x a l
  have := telescope x (a*l) r
  omega

inductive Tree
  | pair
  | comp (left right : Tree)
  deriving Repr

def size : Tree → Nat
  | .pair => 2
  | .comp l r => size l * size r

/-- Outer place values and widths of the frequency and input digits. -/
structure Term where
  a : Nat
  l : Nat
  b : Nat
  r : Nat
  deriving DecidableEq, Repr

def weight (x k : Nat) (t : Term) := part k t.a t.l * part x t.b t.r

/-- In-order traversal alternates signs of the pair transforms and
    the twiddles between them. -/
def terms : Tree → Nat → Nat → List Term
  | .pair, a, b => [⟨a,2,b,2⟩]
  | .comp l r, a, b =>
    terms l a (b*size r) ++ [⟨a,size l,b,size r⟩] ++ terms r (a*size l) b

def exponent (ts : List Term) (x k : Nat) := (ts.map (weight x k)).sum

/-- The missing rectangle is a multiple of the root's period. -/
theorem rectangle (tree : Tree) (x k a b : Nat) :
    ∃ q, exponent (terms tree a b) x k + a*b*size tree*q =
      part k a (size tree) * part x b (size tree) := by
  induction tree generalizing a b with
  | pair => exact ⟨0, by simp [terms, exponent, size, weight]⟩
  | comp l r ihl ihr =>
    obtain ⟨p,hp⟩ := ihl a (b*size r)
    obtain ⟨q,hq⟩ := ihr (a*size l) b
    let u := k % (a*size l*size r) / (a*size l)
    let v := x % (b*size r*size l) / (b*size r)
    have hu : part k (a*size l) (size r) = u*(a*size l) := rfl
    have hv : part x (b*size r) (size l) = v*(b*size r) := rfl
    refine ⟨p+q+u*v, ?_⟩
    simp only [terms, size, exponent, List.map_append, List.sum_append,
      List.map_cons, List.map_nil, List.sum_cons, List.sum_nil, Nat.add_zero, weight]
    unfold exponent at hp hq
    rw [split k a, Nat.mul_comm (size l) (size r), split x b]
    rw [hu,hv]
    rw [hv] at hp
    rw [hu] at hq
    grind

/-- At a cut the remaining input digit and completed frequency digit
    identify the path from input x to output k. -/
def slot (x k g f : Nat) := x%f*g + k%g

theorem ports (x k g b : Nat) (hg : 0 < g) :
    let i := x%b*g + k%g
    slot x k g (b*2) = i + (x/b%2)*(g*b) ∧
    slot x k (g*2) b = Layer.dest g i (k/g%2) := by
  intro i
  have hd := Layer.digit g (x%b) (k%g) (Nat.mod_lt k hg)
  have hx := telescope x b 2
  have hk := telescope k g 2
  simp only [part, Nat.mod_mul_right_div_self] at hx hk
  unfold slot i Layer.dest
  rw [hd.1, hd.2, ← hx, ← hk]
  constructor <;> grind

/-- Substitute the slot in structure::stage::phase at an interior cut. -/
theorem twiddle (x k a l b r : Nat) (hg : 0 < a*l) :
    let g := a*l
    let s := slot x k g (b*r)
    s%g/a * (s/g/b) * a * b = weight x k ⟨a,l,b,r⟩ := by
  intro g s
  have hd := Layer.digit g (x%(b*r)) (k%g) (Nat.mod_lt k hg)
  unfold s slot
  rw [hd.1, hd.2]
  unfold weight part
  dsimp [g]
  grind

theorem coefficient (tree : Tree) (x k : Nat) (hx : x < size tree)
    (hk : k < size tree) :
    ∃ q, exponent (terms tree 1 1) x k + size tree*q = x*k := by
  obtain ⟨q,h⟩ := rectangle tree x k 1 1
  refine ⟨q, ?_⟩
  simpa [part, Nat.mod_eq_of_lt hx, Nat.mod_eq_of_lt hk, Nat.mul_comm k x] using h

open CyclicSquare Lean.Grind.Semiring

/-- Only the high operand sent to the difference port is negated. -/
theorem sign (x k a b : Nat) (half : a*b = 32768) :
    root ^ weight x k ⟨a,2,b,2⟩ =
      if k/a%2 = 1 ∧ x/b%2 = 1 then (-1 : K) else 1 := by
  simp only [weight, part, Nat.mod_mul_right_div_self]
  have h : root ^ 32768 = -1 := by
    rw [show 32768 = (2^15 : Nat) by decide, ← powers]
    decide +kernel
  rcases (show k/a%2 = 0 ∨ k/a%2 = 1 by omega) with p|p <;>
    rcases (show x/b%2 = 0 ∨ x/b%2 = 1 by omega) with q|q <;>
    simp [p,q,half,h,pow_zero]

def pathSum (ts : List Term) (input : I → K) (k : I) :=
  total domain fun i => input i * root ^ exponent ts i.val k.val

theorem correspondence (ts : List Term) (tree : Tree)
    (width : size tree = 65536) (layout : ts = terms tree 1 1)
    (input : I → K) (k : I) :
    pathSum ts input k = fourier input k := by
  have point (i : I) : root ^ exponent ts i.val k.val = phase k i := by
    obtain ⟨q,h⟩ := coefficient tree i.val k.val (by rw [width]; exact i.isLt) (by rw [width]; exact k.isLt)
    rw [width] at h
    unfold phase
    rw [layout, ← h, pow_add, cycles, mul_one]
  unfold pathSum fourier
  simp only [point]


/-- Read the two exterior strides of each layer in execution order.
    The opening twiddle has prefix one, so its exponent is zero.
    Every layer also contributes a possible sign. -/
def readRows (g f : Nat) : List (Nat × Nat) → List Term
  | [] => []
  | (a,b)::rest =>
    let gap : List Term := if g = 1 then [] else [⟨a,g/a,b,f/b⟩]
    gap ++ [⟨g,2,f/2,2⟩] ++ readRows (g*2) (f/2) rest

def rowsFor : Tree → Nat → Nat → List (Nat × Nat)
  | .pair, _, _ => []
  | .comp l r, a, b =>
    rowsFor l a (b*size r) ++ [(a,b)] ++ rowsFor r (a*size l) b

theorem opening (s a b : Nat) : s%1/a * (s/1/b) * a * b = 0 := by simp [Nat.mod_one]

def Valid (rows : List (Nat × Nat)) (tree : Tree) : Prop :=
  size tree = 65536 ∧ rows = (1,1) :: rowsFor tree 1 1 ∧
    readRows 1 65536 rows = terms tree 1 1

instance (rows : List (Nat × Nat)) (tree : Tree) : Decidable (Valid rows tree) := by
  unfold Valid
  infer_instance

theorem emitted (rows : List (Nat × Nat)) (tree : Tree) (checked : Valid rows tree)
    (input : I → K) (k : I) :
    pathSum (readRows 1 65536 rows) input k = fourier input k :=
  correspondence _ tree checked.1 checked.2.2 input k

#print axioms ports
#print axioms twiddle
#print axioms coefficient
#print axioms sign
#print axioms emitted
end PathPhase
