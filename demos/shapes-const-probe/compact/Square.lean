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
