import Layer

namespace Layer.Leading

variable {α : Type}

/-- The first layer has prefix 1. At the next cut, before = 1 and
    after = t, where the complete transform has size 4*t. -/
def exponent (t step slot : Nat) :=
  if step = 0 then 0 else (slot % 2) * (slot / 2 / t) * t

def ordinary (t : Nat) (scale : Nat → α → α) (combine : Nat → α → α → α) :
    Butterfly α :=
  fun step slot a b bit =>
    combine bit (scale (exponent t step slot) a) (scale (exponent t step (slot + 2*t)) b)

/-- Registers after two layers, indexed by the output frequency's low
    and high bits. The sole remaining scaling is the fourth root. -/
def registers (t r lo hi : Nat) (input : Nat → α) (scale : Nat → α → α)
    (combine : Nat → α → α → α) :=
  let a := combine lo (input r) (input (r+2*t))
  let b := combine lo (input (r+t)) (input (r+3*t))
  combine hi a (if lo = 0 then b else scale t b)

theorem phases (t r lo : Nat) (hr : r < t) (hl : lo < 2) :
    exponent t 1 (2*r+lo) = 0 ∧
    exponent t 1 (2*r+lo+2*t) = lo*t := by
  have a := digit 2 r lo hl
  have b := digit 2 (1*t+r) lo hl
  have c := digit t 1 r hr
  rw [show r*2+lo = 2*r+lo by omega] at a
  rw [show (1*t+r)*2+lo = 2*r+lo+2*t by omega] at b
  rw [Nat.one_mul] at c
  simp [exponent, a.1, a.2, b.1, b.2, c.1, Nat.div_eq_of_lt hr]

theorem correspondence (t r lo hi : Nat) (hr : r < t) (hl : lo < 2) (hh : hi < 2)
    (input : Nat → α) (scale : Nat → α → α) (unit : ∀ x, scale 0 x = x)
    (combine : Nat → α → α → α) :
    whole (ordinary t scale combine) input 0 (2*t) 2 (4*r+lo+2*hi) =
      registers t r lo hi input scale combine := by
  have h := phases t r lo hr hl
  have e : undo 2 (4*r+lo+2*hi) = 2*r+lo := by unfold undo; omega
  have bit : (4*r+lo+2*hi)/2%2 = hi := by omega
  have lower : undo 1 (2*r+lo) = r := by unfold undo; omega
  have upper : undo 1 (2*r+lo+2*t) = r+t := by unfold undo; omega
  have zero (s : Nat) : exponent t 0 s = 0 := rfl
  simp only [whole, ordinary, registers, Nat.reducePow, Nat.reduceMul, e, bit,
    lower, upper, h.1, h.2, zero, unit, Nat.div_one,
    show (2*r+lo)%2 = lo by omega, show (2*r+lo+2*t)%2 = lo by omega,
    show r+t+2*t = r+3*t by omega]
  rcases (show lo = 0 ∨ lo = 1 by omega) with rfl | rfl <;> simp [unit]

structure Op where
  low : Nat
  high : Nat
  sum : Nat
  diff : Nat
  left : Nat
  right : Nat

structure Plan where
  a : Op
  b : Op
  c : Op
  d : Op

/-- Each operation reads its own layer's immutable input. The second
    operation writes over the first only if the trace aliases outputs. -/
def runOp (t : Nat) (scale : Nat → α → α) (combine : Nat → α → α → α)
    (src dst : Nat → α) (op : Op) (k : Nat) : α :=
  let weight := fun e x => if e = 0 then x else scale (e*t) x
  let pair := fun bit => combine bit (weight op.left (src op.low)) (weight op.right (src op.high))
  if k = op.diff then pair 1 else if k = op.sum then pair 0 else dst k

def replay (p : Plan) (t r : Nat) (input : Nat → α) (scale : Nat → α → α)
    (combine : Nat → α → α → α) (scratch : Nat → α) : Nat → α :=
  let layer := fun x y src dst =>
    runOp t scale combine src (runOp t scale combine src dst x) y
  let xs := fun i => input (r+i*t)
  layer p.c p.d (layer p.a p.b xs scratch) xs

end Layer.Leading
#print axioms Layer.Leading.correspondence
