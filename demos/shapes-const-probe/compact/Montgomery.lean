import Guard
import Nested
import Square

namespace BabyBear

abbrev P := 2013265921
abbrev R := 4294967296
abbrev neg := 2013265919
abbrev inv := 943718400

-- The same integer equation gives both inverse constants.
theorem constants : 1 + neg * P = inv * R := by decide

def carry (lo : Nat) := if lo = 0 then 0 else 1

/-- The low word cancels exactly. No low half of q*P needs to be
    materialized by the reduction. The second equality records the
    quotient needed to compare reduction with modular multiplication. -/
theorem correction (lo : Nat) (hl : lo < R) :
    let q := lo * neg % R
    lo + q*P % R = carry lo * R ∧
    q*P / R + carry lo + lo*neg/R*P = lo*inv := by
  intro q
  have eq : lo + q*P + lo*neg/R*P*R = lo*inv*R := by
    unfold q
    unfold neg inv P R at *
    omega
  have cancel : lo + q*P % R = carry lo * R := by
    by_cases h : lo = 0
    · subst lo
      simp [q, carry]
    · simp only [carry, h, ↓reduceIte]
      unfold neg inv P R at *
      omega
  refine ⟨cancel, ?_⟩
  unfold neg inv P R at *
  omega

def subtract (u : Nat) := if u ≥ P then u-P else u

theorem once (u : Nat) (hu : u < 2*P) : subtract u = u % P := by
  unfold subtract
  split
  · next h => rw [Nat.mod_eq_sub_mod h, Nat.mod_eq_of_lt (by omega)]
  · next h => exact (Nat.mod_eq_of_lt (by omega)).symm

/-- A widening provider returns the high word first. -/
abbrev Wide := Nat → Nat → Nat × Nat
def exactWide (w : Wide) := ∀ x y, x < R → y < R → w x y = (x*y/R, x*y%R)

def redc (w : Wide) (hi lo : Nat) :=
  let q := lo * neg % R
  subtract (hi + (w q P).1 + carry lo)

theorem reduce (w : Wide) (hw : exactWide w) (hi lo : Nat) (hh : hi < P) (hl : lo < R) :
    redc w hi lo = (hi*R+lo)*inv % P := by
  let q := lo * neg % R
  have hq : q < R := Nat.mod_lt _ (by decide)
  have bound : q*P/R < P := by
    apply (Nat.div_lt_iff_lt_mul (by decide : 0 < R)).mpr
    unfold R P at *
    omega
  have hc : carry lo ≤ 1 := by unfold carry; split <;> decide
  let u := hi + q*P/R + carry lo
  have hu : u < 2*P := by unfold u; omega
  have eq : u + (hi*neg + lo*neg/R)*P = (hi*R+lo)*inv := by
    have h := (correction lo hl).2
    unfold u q
    unfold R P inv neg at *
    omega
  change subtract (hi + (w q P).1 + carry lo) = _
  rw [hw q P hq (by decide)]
  change subtract u = _
  rw [once u hu, ← eq, Nat.add_mul_mod_self_right]

def product (w : Wide) (x y : Nat) :=
  let words := w x y
  redc w words.1 words.2

theorem multiply (w : Wide) (hw : exactWide w) (x y : Nat) (hx : x < P) (hy : y < P) :
    product w x y = x*y*inv % P := by
  have h := Guard.highWord x y P (by unfold P at hx; omega) hy
  unfold product
  rw [hw x y (by unfold P R at *; omega) (by unfold P R at *; omega)]
  change redc w (x*y/R) (x*y%R) = _
  rw [reduce w hw _ _ h (Nat.mod_lt _ (by decide)), Nat.mul_comm (x*y/R), Nat.div_add_mod]

open CyclicSquare
theorem contract (w : Wide) (hw : exactWide w) (x y : K) :
    product w x.val y.val = (mont x y).val := by
  rw [multiply w hw x.val y.val x.isLt y.isLt]
  change _ = (x.val*y.val % P)*inv % P
  rw [Nat.mod_mul_mod]

#print axioms correction
#print axioms contract
end BabyBear

namespace BabyBear

/-- The two carry orders in wide32. The low word retains exactly
    sixteen bits of the shifted term. Nested.bounds covers the partial sums. -/
def limbs (serial : Bool) (x y : Nat) : Nat × Nat :=
  let al := x%65536
  let ah := x/65536
  let bl := y%65536
  let bh := y/65536
  let low := al*bl
  if serial then
    let left := ah*bl + low/65536
    let right := al*bh + left%65536
    (ah*bh + left/65536 + right/65536, low%65536 + right%65536*65536)
  else
    let mid := low/65536 + (al*bh)%65536 + (ah*bl)%65536
    (ah*bh + (al*bh)/65536 + (ah*bl)/65536 + mid/65536, low%65536 + mid%65536*65536)

theorem both (serial : Bool) : exactWide (limbs serial) := by
  intro x y hx hy
  have hx' : x%65536 + x/65536*65536 = x := by omega
  have hy' : y%65536 + y/65536*65536 = y := by omega
  have a := Nested.serial (x%65536) (x/65536) (y%65536) (y/65536)
  have b := Nested.parallel (x%65536) (x/65536) (y%65536) (y/65536)
  dsimp only at a b
  rw [hx', hy'] at a b
  cases serial <;> apply Prod.ext <;> simp only [limbs, R, Bool.false_eq_true, ↓reduceIte] <;> omega

open CyclicSquare

theorem bothProducts (serial : Bool) (x y : K) :
    product (limbs serial) x.val y.val = (mont x y).val :=
  contract _ (both serial) x y

theorem normalizedSquareWords (first second : Bool) (x : K) :
    product (limbs second) (product (limbs first) x.val x.val)
      (((2:K)^(32-16 : Nat) * (2:K)^32).val) = (2013235201 * (x*x)).val := by
  rw [bothProducts, bothProducts, ← normalized]
  rfl

/-- from_rep(1 << 16) multiplies by R² and reduces once. -/
theorem scaleWord (serial : Bool) :
    product (limbs serial) 65536 1172168163 =
      (((2:K)^(32-16 : Nat) * (2:K)^32).val) := by
  rw [multiply _ (both serial) _ _ (by decide) (by decide)]
  decide +kernel

def pointwise (first second : Bool) (x : K) : K :=
  Fin.ofNat P (product (limbs second) (product (limbs first) x.val x.val)
    (product (limbs second) 65536 1172168163))

theorem pointwise_eq (first second : Bool) (x : K) :
    pointwise first second x = 2013235201 * (x*x) := by
  unfold pointwise
  rw [scaleWord, normalizedSquareWords]
  apply Fin.ext
  exact Nat.mod_eq_of_lt (Fin.isLt _)

/-- Even the inner multiplication and the rescaling can use independent
    carry schedules at every frequency. -/
theorem cyclic (first second : I → Bool) (x : I → K) :
    fourier (fun k => pointwise (first k) (second k) (fourier x (-k))) = convolution x x := by
  simp only [pointwise_eq]
  exact square x

-- The table fast path compares the raw word with the Montgomery one.
def scaled (serial : Bool) (x w : Nat) :=
  if w = 268435454 then x % P else product (limbs serial) (x%P) (w%P)

theorem scaled_eq (serial : Bool) (x w : Nat) :
    scaled serial x w = (mont (Fin.ofNat P x) (Fin.ofNat P w)).val := by
  have h := bothProducts serial (Fin.ofNat P x) (Fin.ofNat P w)
  unfold scaled
  split
  · next e =>
      subst w
      have one : (Fin.ofNat P 268435454 : K) = (2:K)^32 := by decide +kernel
      rw [one, mont, Fin.mul_assoc, montScale, Fin.mul_one]
      rfl
  · exact h

#print axioms scaled_eq
#print axioms cyclic

#print axioms bothProducts
#print axioms normalizedSquareWords
end BabyBear
