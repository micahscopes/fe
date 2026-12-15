import Std

/- One inverse at the end of an exclusive scan. The recursive descent
   retains each prefix. Unwinding performs the reverse sweep. -/
namespace Inversion

structure Laws (K : Type) where
  zero : K
  one : K
  mul : K → K → K
  inv : K → K
  unit : ∀ x, mul one x = x
  assoc : ∀ a b c, mul (mul a b) c = mul a (mul b c)
  comm : ∀ a b, mul a b = mul b a
  distinct : one ≠ zero
  closed : ∀ a b, a ≠ zero → b ≠ zero → mul a b ≠ zero
  cancel : ∀ x, x ≠ zero → mul (inv x) x = one
  unique : ∀ x y, x ≠ zero → mul y x = one → y = inv x
  atZero : inv zero = zero

variable {K : Type} [DecidableEq K] (f : Laws K)

def safe (x : K) := if x = f.zero then f.one else x

def sweep (acc : K) : List K → K × List K
  | [] => (f.inv acc, [])
  | x :: xs =>
    let y := safe f x
    let (carry, rest) := sweep (f.mul acc y) xs
    let value := if x = f.zero then f.zero else f.mul carry acc
    (f.mul carry y, value :: rest)

theorem invariant (xs : List K) (p : K) (hp : p ≠ f.zero) :
    sweep f p xs = (f.inv p, xs.map f.inv) := by
  induction xs generalizing p with
  | nil => rfl
  | cons x xs ih =>
    let y := safe f x
    have hy : y ≠ f.zero := by
      by_cases h : x = f.zero
      · simpa [y, safe, h] using f.distinct
      · simp [y, safe, h]
    have hn := f.closed p y hp hy
    let c := f.inv (f.mul p y)
    have h₁ : f.mul c y = f.inv p := by
      apply f.unique p _ hp
      rw [f.assoc, f.comm y p]
      exact f.cancel _ hn
    have h₂ : f.mul c p = f.inv y := by
      apply f.unique y _ hy
      rw [f.assoc]
      exact f.cancel _ hn
    rw [sweep, ih _ hn, List.map_cons]
    change (f.mul c y, (if x = f.zero then f.zero else f.mul c p) :: xs.map f.inv) = _
    rw [h₁, h₂]
    by_cases h : x = f.zero
    · simp [h, f.atZero]
    · simp [h, y, safe]

theorem batch (xs : List K) :
    (sweep f f.one xs).2 = xs.map f.inv := by
  rw [invariant f xs _ f.distinct]

end Inversion
#print axioms Inversion.batch
