// Read the output of the Fe plan interpreter. Emit closed natural
// numbers only. Lean checks publication, the work cap and the lower bound.
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
const stops=JSON.parse(readFileSync(process.argv[2]))
assert.equal(stops.length,28)
assert.ok(stops.every(x=>Number.isSafeInteger(x)&&x>=0&&x<=15))
console.log(readFileSync(new URL('../Checkpoints.lean',import.meta.url),'utf8'))
console.log('namespace Checkpoints')
for(let k=1;k<=14;k++){
    const a=stops[2*k-2],b=stops[2*k-1]
    console.log(`
theorem cut${k} :
    (0 < ${a} ∧ ${a} < ${b} ∧ ${b} < 15) ∧
    (${a} = ${k} ∨ ${b} = ${k}) ∧
    peak ${a} (${b}-${a}) (15-${b}) ≤ 7 ∧
    ∀ x y z, x+y+z = 15 → (x = ${k} ∨ x+y = ${k}) →
      peak ${a} (${b}-${a}) (15-${b}) ≤ peak x y z := by
  exact ⟨by decide, by decide, by decide,
    optimal 15 ${k} ${a} (${b}-${a}) (15-${b}) (by decide)⟩`)
}
console.log('end Checkpoints')
