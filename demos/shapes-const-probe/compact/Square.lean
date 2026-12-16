import Std

namespace CyclicSquare

/-- The two forward passes need only the convolution law and the
    forward inversion law with normalization on the inner spectrum.
    No assumption about the cost or placement of the passes is used. -/
theorem compose {V : Type} (F normalizeReverse square convolutionSquare : V → V)
    (recover : ∀ x, F (normalizeReverse (F x)) = x)
    (product : ∀ x, F (convolutionSquare x) = square (F x))
    (x : V) :
    F (normalizeReverse (square (F x))) = convolutionSquare x := by
  rw [← product x, recover]

/-- Derive the inner normalization law from the usual output-side
    inversion identity and commutation with the transform. -/
theorem inner {V : Type} (F normalizeReverse : V → V)
    (recover : ∀ x, normalizeReverse (F (F x)) = x)
    (commute : ∀ y, F (normalizeReverse y) = normalizeReverse (F y))
    (x : V) : F (normalizeReverse (F x)) = x := by
  rw [commute, recover]

def reverseIndex (n k : Nat) := if k = 0 then 0 else n - k

theorem reversal (n k : Nat) (hk : k < n) :
    reverseIndex n k < n ∧ reverseIndex n (reverseIndex n k) = k := by
  unfold reverseIndex
  split <;> split <;> omega

theorem scale : (65536 * (2013265921 - 30720)) % 2013265921 = 1 := by decide

end CyclicSquare

namespace CyclicSquare
open Lean.Grind.Semiring

abbrev K := Fin 2013265921
abbrev I := Fin 65536

def total (s : List I) (f : I → K) : K := (s.map f).sum

theorem distribute (s : List I) (a : K) (f : I → K) :
    total s f * a = total s (fun i => f i * a) := by
  induction s <;> simp [total, List.sum_cons] at * <;> grind

theorem exchange (s t : List I) (f : I → I → K) :
    total s (fun i => total t (f i)) = total t (fun j => total s (fun i => f i j)) := by
  have add (g h : I → K) :
      total t (fun i => g i + h i) = total t g + total t h := by
    induction t <;> simp [total, List.sum_cons] at * <;> grind
  induction s with
  | nil =>
    induction t <;> simp [total, List.sum_cons] at * <;> grind
  | cons a s ih =>
    change total (a :: s) _ = _
    have step (u : I → K) : total (a :: s) u = u a + total s u := by
      simp [total, List.sum_cons]
    simp only [step, ih, add]

theorem pick (s : List I) (j : I) (a : K) (f : I → K) (h : s.Nodup) :
    total s (fun i => (if j = i then a else 0) * f i) =
      if j ∈ s then a * f j else 0 := by
  induction s with
  | nil => simp [total]
  | cons i s ih =>
    obtain ⟨hi, hs⟩ := List.nodup_cons.mp h
    specialize ih hs
    simp only [total, List.map_cons, List.sum_cons, List.mem_cons] at *
    split <;> grind

end CyclicSquare

namespace CyclicSquare
open Lean.Grind.Semiring

def root : K := 1421947380

def squares (x : K) : Nat → K
  | 0 => x
  | n+1 => squares (x*x) n

theorem powers (x : K) (n : Nat) : squares x n = x ^ (2^n) := by
  induction n with
  | zero => simp [squares, pow_one]
  | succ n ih =>
    have step (y : K) : squares (y*y) n = squares y n * squares y n := by
      clear ih
      induction n generalizing y with
      | zero => rfl
      | succ n ih => exact ih (y*y)
    rw [squares, step, ih, Nat.pow_succ, Nat.mul_two, pow_add]

theorem period : root ^ 65536 = 1 := by
  rw [show 65536 = (2^16 : Nat) by decide]
  rw [← powers]
  decide +kernel

def phase (k i : I) : K := root ^ (i.val * k.val)

theorem character (k i j : I) : phase k (i+j) = phase k i * phase k j := by
  have cycles (m : Nat) : root ^ (65536*m) = 1 := by
    induction m with
    | zero => exact pow_zero root
    | succ m ih => rw [Nat.mul_succ, pow_add, ih, period]; decide
  unfold phase
  rw [Fin.val_add, ← pow_add, ← Nat.add_mul]
  generalize i.val + j.val = a
  conv => rhs; rw [← Nat.mod_add_div a 65536, Nat.add_mul, Nat.mul_assoc, pow_add, cycles]
  grind

end CyclicSquare

namespace CyclicSquare

def domain := List.finRange 65536

def fourier (x : I → K) (k : I) := total domain (fun i => x i * phase k i)

def convolution (x y : I → K) (r : I) :=
  total domain fun i => total domain fun j => if i+j = r then x i * y j else 0

theorem product (x y : I → K) (k : I) :
    fourier (convolution x y) k = fourier x k * fourier y k := by
  unfold fourier convolution
  simp only [distribute]
  rw [exchange]
  apply congrArg (total domain)
  funext i
  rw [exchange]
  have swap (a b : K) : a * b = b * a := by grind
  rw [swap (x i * phase k i), distribute]
  apply congrArg (total domain)
  funext j
  rw [pick domain _ _ _ (List.nodup_finRange 65536), ite_eq_left (show i+j ∈ domain from List.mem_finRange _), character]
  grind

end CyclicSquare

namespace CyclicSquare

def normalizeReverse (y : I → K) (k : I) : K := 2013235201 * y (-k)

theorem square (invert : ∀ x, fourier (normalizeReverse (fourier x)) = x)
    (x : I → K) :
    fourier (normalizeReverse (fun k => fourier x k * fourier x k)) = convolution x x := by
  exact compose fourier normalizeReverse (fun y k => y k * y k)
    (fun y => convolution y y) invert (fun y => funext (product y y)) x

#print axioms square
end CyclicSquare
