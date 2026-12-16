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

theorem cycles (m : Nat) : root ^ (65536*m) = 1 := by
  induction m with
  | zero => exact pow_zero root
  | succ m ih => rw [Nat.mul_succ, pow_add, ih, period]; decide

def phase (k i : I) : K := root ^ (i.val * k.val)

theorem character (k i j : I) : phase k (i+j) = phase k i * phase k j := by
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


open Lean.Grind.Semiring

theorem symmetric (k i : I) : phase k i = phase i k := by
  unfold phase
  rw [Nat.mul_comm]

theorem half (k : I) (hk : k ≠ 0) : ∃ h : I, k*h = 32768 := by
  have descend (n : Nat) (z : k * (2^n : I) = 0) : ∃ h : I, k*h = 32768 := by
    induction n with
    | zero => rw [pow_zero] at z; grind
    | succ n ih =>
      by_cases h : k * (2^n : I) = 0
      · exact ih h
      refine ⟨2^n, ?_⟩
      rw [pow_succ] at z
      generalize (2:I)^n = t at *
      have hz : k*t + k*t = 0 := by grind
      have a := congrArg Fin.val hz
      rw [Fin.val_add] at a
      have b : (k*t).val ≠ 0 := fun x => h (Fin.ext x)
      change ((k*t).val + (k*t).val) % 65536 = 0 at a
      apply Fin.ext
      change (k*t).val = 32768
      omega
  apply descend 16
  rw [show (2:I)^16 = 0 by decide +kernel]
  grind

theorem opposite (k : I) (hk : k ≠ 0) : ∃ h : I, phase k h = -1 := by
  obtain ⟨h, eq⟩ := half k hk
  refine ⟨h, ?_⟩
  have rem := congrArg Fin.val eq
  rw [Fin.val_mul] at rem
  change k.val * h.val % 65536 = 32768 at rem
  unfold phase
  rw [Nat.mul_comm, ← Nat.mod_add_div (k.val * h.val) 65536, rem, pow_add, cycles]
  rw [show 32768 = (2^15 : Nat) by decide, ← powers]
  decide +kernel

theorem shift (f : I → K) (h : I) :
    total domain (fun j => f (j+h)) = total domain f := by
  have perm : (domain.map (fun j => j+h)).Perm domain := by
    have nodup : domain.Nodup := List.nodup_finRange _
    apply (List.perm_ext_iff_of_nodup (List.Pairwise.map _ _ nodup) nodup).mpr
    · intro a
      constructor
      · intro _; exact List.mem_finRange _
      · intro _
        exact List.mem_map.mpr ⟨a-h, List.mem_finRange _, by grind⟩
    · intro a b hab; change a ≠ b at hab; change a+h ≠ b+h; grind
  have same (s t : List I) (p : s.Perm t) : total s f = total t f := by
    induction p with
    | nil => rfl
    | cons _ _ ih => simp only [total, List.map_cons, List.sum_cons] at *; rw [ih]
    | swap => simp only [total, List.map_cons, List.sum_cons]; grind
    | trans _ _ ih jh => exact ih.trans jh
  simpa only [total, List.map_map, Function.comp_def] using same _ _ perm

theorem orthogonal (k : I) :
    total domain (phase k) = if k = 0 then 65536 else 0 := by
  split
  next hz =>
    subst k
    have ones (s : List I) : total s (phase 0) = Fin.ofNat 2013265921 s.length := by
      induction s with
      | nil => rfl
      | cons i s ih =>
        have one : phase 0 i = 1 := by
          unfold phase
          rw [Fin.val_zero, Nat.mul_zero, pow_zero]
        simp only [total, List.map_cons, List.sum_cons, one, List.length_cons] at *
        rw [ih]; apply Fin.ext; rw [Fin.val_add]; simp [Fin.ofNat, Nat.add_comm, Nat.add_mod_mod]
    rw [ones, show domain.length = 65536 from List.length_finRange]
    rfl
  next hn =>
    obtain ⟨h, hh⟩ := opposite k hn
    have eq := shift (phase k) h
    simp only [character, hh, ← distribute] at eq
    have inv : (1006632961 : K) * 2 = 1 := by decide
    generalize total domain (phase k) = x at *
    grind

theorem cancel (k i : I) (a : K) :
    total domain (fun j => 2013235201 * (a * phase (-j) i) * phase k j) =
      (if k = i then 1 else 0) * a := by
  have point (j : I) : phase (-j) i * phase k j = phase (k-i) j := by
    rw [symmetric (-j) i, symmetric k j, symmetric (k-i) j]
    have neg : phase i (-j) = phase j (-i) := by
      have h : phase i (-j) * phase i j = 1 := by
        rw [← character, show -j+j = 0 by grind]
        unfold phase
        rw [Fin.val_zero, Nat.zero_mul, pow_zero]
      have g : phase j (-i) * phase i j = 1 := by
        rw [symmetric i j, ← character, show -i+i = 0 by grind]
        unfold phase
        rw [Fin.val_zero, Nat.zero_mul, pow_zero]
      grind
    rw [neg, ← character, show -i+k = k-i by grind]
  have swap (j : I) : 2013235201 * (a * phase (-j) i) * phase k j =
      phase (k-i) j * (2013235201 * a) := by
    rw [← point]; grind
  simp only [swap, ← distribute, orthogonal]
  have norm : (65536 : K) * 2013235201 = 1 := by decide
  split <;> split <;> grind

theorem invert (x : I → K) : fourier (normalizeReverse (fourier x)) = x := by
  funext k
  unfold fourier normalizeReverse
  have swap (a : K) : (2013235201 : K) * a = a * 2013235201 := by grind
  simp only [swap, distribute]
  rw [exchange]
  have eq (i : I) :
      total domain (fun j => x i * phase (-j) i * 2013235201 * phase k j) =
        (if k = i then 1 else 0) * x i := by
    simpa only [swap] using cancel k i (x i)
  simp only [eq]
  rw [pick domain k 1 x (List.nodup_finRange 65536),
      ite_eq_left (show k ∈ domain from List.mem_finRange _)]
  grind

theorem square (x : I → K) :
    fourier (normalizeReverse (fun k => fourier x k * fourier x k)) = convolution x x := by
  exact compose fourier normalizeReverse (fun y k => y k * y k)
    (fun y => convolution y y) invert (fun y => funext (product y y)) x


theorem rootFromGenerator : (31 : K) ^ ((2013265921 - 1) / 65536 : Nat) = root := by
  have iterate (n : Nat) : (31 : K) ^ (15 * 2^n : Nat) = ((31 : K)^15) ^ (2^n : Nat) := by
    induction n with
    | zero => rw [Nat.pow_zero, Nat.mul_one, pow_one]
    | succ n ih =>
      rw [Nat.pow_succ, Nat.mul_two, Nat.mul_add, pow_add, pow_add, ih]
  rw [show (2013265921 - 1) / 65536 = 15 * 2^11 by decide, iterate, ← powers]
  decide +kernel

theorem negativeFrequency (k : I) : reverseIndex 65536 k.val = (-k).val := by
  rw [Fin.val_neg]
  unfold reverseIndex
  simp

/-- Mathematical contract of one Montgomery multiplication on residue words. -/
def mont (x y : K) : K := x * y * 943718400

theorem montScale : (2:K)^32 * 943718400 = 1 := by decide +kernel

def normalizedSquare (x : K) := mont (mont x x) ((2:K)^(32-16 : Nat) * (2:K)^32)

theorem normalized (x : K) : normalizedSquare x = 2013235201 * (x*x) := by
  unfold normalizedSquare mont
  have c : (2:K)^32 = 268435454 := by decide +kernel
  have d : (2:K)^(32-16 : Nat) = 65536 := by decide +kernel
  rw [c,d]
  grind

theorem composed (x : I → K) :
    fourier (fun k => normalizedSquare (fourier x (-k))) = convolution x x := by
  simp only [normalized]
  exact square x

#print axioms composed
end CyclicSquare
