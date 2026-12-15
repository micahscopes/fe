import Std

/- Standalone laws for the Fe shape experiment. This file does not import
   generated Fe IR or make a claim about compiler or shader correctness. -/
namespace ShapeLaw

/-- Input digit i*f+j and output digit u+g*v. Dropping the last term
    is legal in an exponent of a root of order g*f. -/
theorem phase (i f j u g v : Nat) :
    (i*f+j)*(u+g*v) = i*f*u + j*u + j*g*v + i*v*(g*f) := by
  simp only [Nat.add_mul, Nat.mul_add]
  ac_rfl

theorem phaseMod (i f j u g v : Nat) :
    ((i*f+j)*(u+g*v)) % (g*f) = (i*f*u + j*u + j*g*v) % (g*f) := by
  rw [phase, Nat.add_mul_mod_self_right]

/- A summary is ordered. No commutativity is assumed. -/
section Ordered
variable {A : Type} (op : A → A → A)
variable (assoc : ∀ x y z, op (op x y) z = op x (op y z))

include assoc in
theorem rotation (a x b y c : A) :
    op (op (op (op a x) b) y) c = op (op a x) (op (op b y) c) := by
  simp only [assoc]

/-- Exclusive scan with incoming accumulator z. -/
def scan (z : A) : List A → List A
  | [] => []
  | x :: xs => z :: scan (op z x) xs

theorem scanAppend (xs ys : List A) (z : A) :
    scan op z (xs ++ ys) =
      scan op z xs ++ scan op (xs.foldl op z) ys := by
  induction xs generalizing z with
  | nil => simp [scan]
  | cons x xs ih => simp [scan, ih]

include assoc in
theorem applySummary (xs : List A) (a b : A) :
    xs.foldl op (op a b) = op a (xs.foldl op b) := by
  induction xs generalizing b with
  | nil => rfl
  | cons x xs ih => simp only [List.foldl_cons, assoc, ih]

include assoc in
theorem scanWithCache (xs ys : List A) (z e : A) (unit : ∀ a, op a e = a) :
    scan op z (xs ++ ys) =
      scan op z xs ++ scan op (op z (xs.foldl op e)) ys := by
  rw [scanAppend, ← applySummary op assoc xs z e, unit]
end Ordered
end ShapeLaw

#print axioms ShapeLaw.phaseMod
#print axioms ShapeLaw.scanWithCache
#print axioms ShapeLaw.rotation
