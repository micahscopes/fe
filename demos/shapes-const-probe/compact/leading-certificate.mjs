// Emit closed Fe data. The proof below is fixed independently of the trace.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'

const bytes = readFileSync(process.argv[2])
const words = []
const {instance:{exports:fe}} = await WebAssembly.instantiate(bytes, {env:{receive_input(){throw Error('Unexpected input vector')},
    sys_wasm_log_u64:x => words.push(Number(x)),
    __fe_revert(){ throw Error('Fe trap') },
}})
fe.leading_trace()
assert.equal(words.length,24)
assert(words.every((n,i) => Number.isInteger(n) && n >= 0 && n < (i%6 < 4 ? 4 : 2)))
const ops = Array.from({length:4}, (_,i) => '⟨'+words.slice(6*i,6*i+6).join(', ')+'⟩')
console.log(`import Leading
-- Fe Wasm SHA-256 ${createHash('sha256').update(bytes).digest('hex')}
namespace Layer.Leading

def emitted : Plan := ⟨${ops.join(',\n  ')}⟩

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
end Layer.Leading`)
