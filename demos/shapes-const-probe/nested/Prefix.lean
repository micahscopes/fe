import Std

namespace Prefix

/-- A single physical round simulates the ordered logical round. The read
    route may broadcast. Only ownership must be injective. -/
theorem round {A I J : Type} (op : A → A → A)
    (layout : I → J) (source : I → I) (readSlot : J → J)
    (injective : ∀ i k, layout i = layout k → i = k)
    (transport : ∀ i, readSlot (layout i) = layout (source i))
    (physical : J → A) (logical : I → A)
    (rep : ∀ i, physical (layout i) = logical i)
    [DecidableEq I] [DecidableEq J] (i : I) :
    (if readSlot (layout i) = layout i then physical (layout i)
     else op (physical (readSlot (layout i))) (physical (layout i))) =
    (if source i = i then logical i else op (logical (source i)) (logical i)) := by
  rw [transport, rep, rep]
  by_cases h : source i = i
  · simp [h]
  · have h' : layout (source i) ≠ layout i := fun e => h (injective _ _ e)
    simp [h, h']

-- Free monoid interpretation retains exact order and multiplicity.
def stage (xs : List (List Nat)) (half : Nat) : List (List Nat) :=
  (List.range 16).map fun i =>
    let off := i % (2 * half)
    if off < half then xs[i]! else xs[i - off + half - 1]! ++ xs[i]!

def inclusive := [1,2,4,8].foldl stage ((List.range 16).map fun i => [i])

set_option maxRecDepth 4096 in
set_option maxHeartbeats 2000000 in
theorem ordered : ([] :: inclusive) = (List.range 17).map List.range := by decide

#print axioms round
#print axioms ordered
end Prefix

namespace Prefix

-- At the reader port the free monoid records the indices in order,
-- independently of the placement chosen for either half.
def checkpoint := [1,2].foldl stage ((List.range 16).map fun i => [i])
def blocks := (List.range 16).map fun i =>
  (List.range (i%4+1)).map fun j => 4*(i/4)+j

set_option maxRecDepth 4096 in
theorem reader : checkpoint = blocks := by decide

theorem resume : [] :: [4,8].foldl stage blocks = (List.range 17).map List.range := by
  rw [← reader]
  exact ordered

#print axioms reader
#print axioms resume
end Prefix
