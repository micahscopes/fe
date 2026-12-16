// Input is check-layouts.mjs OUT json frontier. Emit data, not a verdict.
// The Lean enumeration starts with a layer-one publication, then takes
// the cartesian product of the three remaining implementation choices.
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
const raw=readFileSync(process.argv[2])
const {plans}=JSON.parse(raw)
const table=Object.values(plans).map(({steps})=>steps.map(step=>
    ['start','width','tiles','groups','publish'].map(key=>{
        const n=step[key]
        assert.ok(Number.isSafeInteger(n)&&n>=0&&n<=65536)
        return n
    })))
console.log(`import Std
-- Launch receipt SHA256 ${createHash('sha256').update(raw).digest('hex')}
namespace Snapshot
abbrev Pass := Nat × Nat
def offers : List Pass := [(1,0),(2,0),(4,0),(7,1),(7,2),(7,4)]
def launch (start : Nat) (p : Pass) : List Nat :=
  let (width, tiles) := p
  let groups := if tiles = 0 then 65536 / (64 * 2^width) else 65536 / (128 * tiles)
  let publication := if start + width = 16 then 2 else if start = 0 then 1 else 0
  [start,width,tiles,groups,publication]

def legal : List (List (List Nat)) :=
  offers.flatMap fun last =>
    offers.flatMap fun mid =>
      offers.filterMap fun first =>
        if 1 + first.1 + mid.1 + last.1 = 16 then
          some [launch 0 (1,0), launch 1 first, launch (1+first.1) mid,
            launch (1+first.1+mid.1) last]
        else none

def observed : List (List (List Nat)) := ${JSON.stringify(table)}

set_option maxRecDepth 10000
set_option maxHeartbeats 2000000
theorem all_launches : observed = legal := by decide +kernel
#print axioms all_launches
end Snapshot`)
