// Only the numeric columns, masks and module digest vary with the Wasm.
// Lean checks the suggested inverse on both sides at every cut.
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'

const bytes=readFileSync(process.argv[2])
const {instance:{exports:fe}}=await WebAssembly.instantiate(bytes,{env:{receive_input(){throw Error('Unexpected input vector')},
    sys_wasm_log_u64(){throw Error('unexpected log')},
    __fe_revert(){throw Error('Fe trap')},
}})
const masks=Array.from({length:7},(_,d)=>fe.exchange_partner(d))
assert(masks.every(x=>Number.isInteger(x)&&x>=0&&x<32))
const forward=Array.from({length:8},(_,d)=>
    Array.from({length:6},(_,i)=>fe.exchange_owner_column(d,i)))
const inverse=forward.map(row=>{
    const basis=[1,2,4,8,16,32]
    assert.deepEqual([...row].sort((a,b)=>a-b),basis)
    return basis.map(x=>2**row.indexOf(x))
})
console.log(`import Owners
-- Fe Wasm SHA-256 ${createHash('sha256').update(bytes).digest('hex')}
namespace Layer.Owners
set_option maxHeartbeats 8000000

def emitted : Plan := ⟨${JSON.stringify(masks)},
  ${JSON.stringify(forward)},
  ${JSON.stringify(inverse)}⟩

theorem checked : valid emitted = true := by decide +kernel

theorem globalResult {α : Type} (f : Butterfly α) (input : Nat → α)
    (r start t k j : Nat) (hk : k < 64) (hj : j < 2) :
    run emitted f input r start t 7 (physical emitted 7 k) j =
      whole f input start (64*(t*2^start)) 7 (writeSlot r start 7 (k+64*j)) :=
  result emitted checked f input r start t k j hk hj

-- The two seven-layer dispatches of [7,2,7,2,4] start at 0 and 9.
-- The concrete stride fixes the distance between the global inputs.
theorem mixed22 {α : Type} (f : Butterfly α) (input : Nat → α)
    (r start i j : Nat) (hr : r < 32768) (hi : i < 64) (hj : j < 2)
    (hs : start = 0 ∨ start = 9) :
    let t := 32768 / 2^start
    let dst := writeSlot r start 7 (owner emitted 7 i + 64*j)
    dst < 4194304 ∧
    run emitted f input r start t 7 i j = whole f input start 2097152 7 dst := by
  intro t dst
  have scale : t * 2^start = 32768 := by
    unfold t
    rcases hs with h | h <;> rw [h] <;> decide
  have a := layout emitted checked 7 i (by decide) hi
  have b := globalResult f input r start t _ j a.1 hj
  rw [a.2.2.1, scale] at b
  have bound := writeBound r start 7 (owner emitted 7 i + 64*j) t
    (by rw [scale]; exact hr) (by change _ < 128; omega)
  rw [scale] at bound
  exact ⟨bound, b⟩

theorem separate (r s start i k j l : Nat)
    (hi : i < 64) (hk : k < 64) (hj : j < 2) (hl : l < 2)
    (hne : r ≠ s ∨ i ≠ k ∨ j ≠ l) :
    writeSlot r start 7 (owner emitted 7 i + 64*j) ≠
      writeSlot s start 7 (owner emitted 7 k + 64*l) := by
  have a := layout emitted checked 7 i (by decide) hi
  have b := layout emitted checked 7 k (by decide) hk
  apply disjointWrites _ _ _ _ _ _ (by change _ < 128; omega) (by change _ < 128; omega)
  by_cases eq : owner emitted 7 i = owner emitted 7 k
  · have same := congrArg (physical emitted 7) eq
    rw [a.2.2.1, b.2.2.1] at same
    omega
  · omega

-- A legal lane number can still be the wrong partner. A valid permutation
-- used at the wrong boundary must fail the ordered route check alone.
example : validStep { emitted with masks := emitted.masks.set 1 8 } 1 = false := by decide +kernel
example : validStep { emitted with forward := emitted.forward.set 2 (emitted.forward.getD 1 []) } 1 = false := by decide +kernel

#print axioms checked
#print axioms globalResult
#print axioms mixed22
#print axioms separate
end Layer.Owners`)
