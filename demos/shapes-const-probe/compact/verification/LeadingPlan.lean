import Leading
-- Fe Wasm SHA-256 26303c63ee22e8387fc5c86cd65425a8ec945b583f7d763e9979f2180b1f3d2f
namespace Layer.Leading

def emitted : Plan := ⟨⟨0, 2, 0, 1, 0, 0⟩,
  ⟨1, 3, 2, 3, 0, 0⟩,
  ⟨0, 2, 0, 2, 0, 0⟩,
  ⟨1, 3, 1, 3, 0, 1⟩⟩

theorem checked {α : Type} (t r lo hi : Nat) (hr : r < t) (hl : lo < 2) (hh : hi < 2)
    (input scratch : Nat → α) (scale : Nat → α → α) (unit : ∀ x, scale 0 x = x)
    (combine : Nat → α → α → α) :
    whole (ordinary t scale combine) input 0 (2*t) 2 (4*r+lo+2*hi) =
      replay emitted t r input scale combine scratch (lo+2*hi) := by
  rw [correspondence t r lo hi hr hl hh input scale unit combine]
  rcases (show lo = 0 ∨ lo = 1 by omega) with rfl | rfl <;>
    rcases (show hi = 0 ∨ hi = 1 by omega) with rfl | rfl <;>
    simp [registers, replay, emitted, runOp]

#print axioms checked
end Layer.Leading
