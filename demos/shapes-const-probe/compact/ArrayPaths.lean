import PathPhase

namespace PathPhase
open CyclicSquare Lean.Grind.Semiring

abbrev Rows := List (Nat × Nat)

def angle (g : Nat) (row : Nat × Nat) (s : Nat) :=
  s%g/row.1 * (s/g/row.2) * row.1 * row.2

def combine (g : Nat) (row : Nat × Nat) (i : Nat) (lo hi : K) (bit : Nat) :=
  let u := lo * root ^ angle g row i
  let v := hi * root ^ angle g row (i+32768)
  if bit = 1 then u - v else u + v

def circuit (rows : Rows) : Layer.Butterfly K :=
  fun d => combine (2^d) (rows[d]?.getD (1,1))

def contribution (f j x : Nat) (v : K) : K := if x%f = j then v else 0

def gap (g f : Nat) (row : Nat × Nat) : List Term :=
  if g = 1 then [] else [⟨row.1,g/row.1,row.2,f/row.2⟩]

def localTerms (g b : Nat) (row : Nat × Nat) :=
  gap g (b*2) row ++ [⟨g,2,b,2⟩]

def fits (g f : Nat) (row : Nat × Nat) :=
  decide (row.1 * (g/row.1) = g ∧ row.2 * (f/row.2) = f)

theorem angleAt (x k g f : Nat) (row : Nat × Nat) (hg : 0 < g)
    (fit : fits g f row = true) :
    angle g row (slot x k g f) = exponent (gap g f row) x k := by
  by_cases h : g = 1
  · simp [h, gap, angle, Nat.mod_one, exponent]
  simp only [fits, decide_eq_true_eq] at fit
  have ht := twiddle x k row.1 (g/row.1) row.2 (f/row.2) (by rwa [fit.1])
  dsimp only at ht
  rw [fit.1,fit.2] at ht
  simpa [angle, gap, h, exponent] using ht

theorem halves (x b : Nat) :
    x%(b*2) = x%b + x/b%2*b := by
  have h := telescope x b 2
  rw [part, Nat.mod_mul_right_div_self] at h
  exact h.symm

/-- Exactly one half contributes when the remaining digit matches. -/
theorem route (x k g b j : Nat) (row : Nat × Nat) (v : K)
    (hg : 0 < g) (hj : j < b) (half : g*b = 32768)
    (fit : fits g (b*2) row = true) :
    combine g row (j*g+k%g)
      (contribution (b*2) j x v) (contribution (b*2) (j+b) x v) (k/g%2) =
    contribution b j x (v * root ^ exponent (localTerms g b row) x k) := by
  have ha := angleAt x k g (b*2) row hg fit
  have hm := Nat.mod_lt x (show 0 < b by omega)
  have hp : exponent (localTerms g b row) x k =
      exponent (gap g (b*2) row) x k + weight x k ⟨g,2,b,2⟩ := by
    simp [exponent, localTerms, List.sum_append]
  rw [hp, pow_add, sign x k g b half, ← ha]
  unfold slot combine contribution
  rw [halves]
  rcases (show x/b%2 = 0 ∨ x/b%2 = 1 by omega) with h|h <;>
    by_cases he : x%b = j <;> by_cases hb : k/g%2 = 1 <;>
    simp [h, he, hb, show (j+b)*g+k%g = j*g+k%g+32768 by
      rw [Nat.add_mul, Nat.mul_comm b g, half]; omega] <;> grind

theorem linear (s : List I) (g i bit : Nat) (row : Nat × Nat) (l r : I → K) :
    combine g row i (total s l) (total s r) bit =
    total s (fun x => combine g row i (l x) (r x) bit) := by
  induction s with
  | nil => simp [total, combine]; split <;> grind
  | cons a s ih =>
    have step (h : I → K) : total (a::s) h = h a + total s h := by
      simp [total, List.sum_cons]
    rw [step, step, step, ← ih]
    unfold combine
    split <;> grind

def buffer (input : I → K) (s : Nat) : K :=
  if h : s < 65536 then input ⟨s,h⟩ else 0

def cut (rows : Rows) (input : I → K) (k : I) (d f : Nat) (ts : List Term) :=
  ∀ j, j < f →
    Layer.whole (circuit rows) (buffer input) 0 32768 d (j*2^d+k.val%2^d) =
    total domain fun x => contribution f j x.val (input x * root ^ exponent ts x.val k.val)

theorem start (rows : Rows) (input : I → K) (k : I) :
    cut rows input k 0 65536 [] := by
  intro j hj
  let z : I := ⟨j,hj⟩
  have same : (fun x : I => contribution 65536 j x.val (input x * root ^ exponent [] x.val k.val)) =
      (fun x => (if z = x then input z else 0) * (1 : K)) := by
    funext x
    simp [contribution, Nat.mod_eq_of_lt x.isLt, exponent, pow_zero]
    by_cases h : x.val = j
    · have : x = z := Fin.ext h
      simp [this, z]
    · have : z ≠ x := fun he => h (congrArg Fin.val he.symm)
      simp [h, this]
  rw [same, pick domain z (input z) (fun _ => 1) (List.nodup_finRange _)]
  simp [domain, Layer.whole, Nat.mod_one, buffer, hj, z, mul_one]

theorem advance (rows : Rows) (input : I → K) (k : I) (d b : Nat) (ts : List Term)
    (row : Nat × Nat) (atRow : rows[d]? = some row)
    (half : 2^d*b = 32768) (fit : fits (2^d) (b*2) row = true)
    (prev : cut rows input k d (b*2) ts) :
    cut rows input k (d+1) b (ts ++ localTerms (2^d) b row) := by
  intro j hj
  have hg : 0 < 2^d := Nat.two_pow_pos _
  let i := j*2^d+k.val%2^d
  have dest : j*2^(d+1)+k.val%2^(d+1) = Layer.dest (2^d) i (k.val/2^d%2) := by
    have h := (ports j k.val (2^d) b hg).2
    simpa [slot, Nat.mod_eq_of_lt hj, Nat.pow_succ, i] using h
  have undo := Layer.recover (2^d) i (k.val/2^d%2) hg (by omega)
  have high : i+32768 = (j+b)*2^d+k.val%2^d := by
    unfold i
    rw [Nat.add_mul, Nat.mul_comm b, half]
    omega
  rw [dest, Layer.whole]
  simp only [Nat.pow_zero, Nat.one_mul, undo.1, undo.2, high, circuit, atRow, Option.getD_some]
  unfold i
  rw [prev j (by omega), prev (j+b) (by omega), linear]
  apply congrArg (total domain)
  funext x
  rw [route x.val k.val _ _ _ row _ hg hj half fit]
  simp [exponent, List.sum_append, pow_add, mul_assoc]

def aligned (d f : Nat) : Rows → Bool
  | [] => decide (d = 16 ∧ f = 1)
  | row :: rest =>
    decide (f = f/2*2 ∧ 2^d*(f/2) = 32768) &&
    fits (2^d) f row && aligned (d+1) (f/2) rest

theorem finish (rows : Rows) (input : I → K) (k : I)
    (rest : Rows) (d f : Nat) (ts : List Term)
    (suffix : rows.drop d = rest) (ok : aligned d f rest = true)
    (prev : cut rows input k d f ts) :
    Layer.whole (circuit rows) (buffer input) 0 32768 16 k.val =
    pathSum (ts ++ readRows (2^d) f rest) input k := by
  induction rest generalizing d f ts with
  | nil =>
    simp only [aligned, decide_eq_true_eq] at ok
    obtain ⟨rfl,rfl⟩ := ok
    have h := prev 0 (by decide)
    simpa [readRows, pathSum, contribution, Nat.mod_one,
      show 2^16 = 65536 by decide, Nat.mod_eq_of_lt k.isLt] using h
  | cons row rest ih =>
    simp only [aligned, Bool.and_eq_true, decide_eq_true_eq] at ok
    obtain ⟨⟨⟨even,half⟩,fit⟩,tail⟩ := ok
    have head : rows[d]? = some row := by
      have h := congrArg (fun s : Rows => s[0]?) suffix
      simpa using h
    have next : rows.drop (d+1) = rest := by
      rw [← List.drop_drop, suffix]
      rfl
    have step := advance rows input k d (f/2) ts row head half
      (by rwa [← even]) (by rwa [← even])
    have h := ih (d+1) (f/2) _ next tail step
    simpa only [readRows, localTerms, gap, ← even, Nat.pow_succ, List.append_assoc] using h

theorem arrayFourier (rows : Rows) (tree : Tree) (valid : Valid rows tree)
    (ok : aligned 0 65536 rows = true) (input : I → K) (k : I) :
    Layer.whole (circuit rows) (buffer input) 0 32768 16 k.val = fourier input k := by
  rw [finish rows input k rows 0 65536 [] rfl ok (start rows input k)]
  exact emitted rows tree valid input k

#print axioms route
#print axioms advance
#print axioms arrayFourier
end PathPhase
