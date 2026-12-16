// Read closed constants only. Shape definitions and the checker live in Lean.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'

console.log('import Packed\nopen Layer.Packed\nset_option maxHeartbeats 4000000')
for(const [file,shape] of [
    ['cached','bush 4'], ['cachedWin','bush 4'],
    ['cached2','bush 4'], ['cached4','bush 4'],
    ...['striped2','striped4','striped8'].map(file=>[file,'Shape.join (bush 4) (chain false 5)']),
    ['cachedL','chain true 15'], ['cachedR','chain false 15'],
    ['cached22','Shape.join (bush 4) (chain false 5)'],
]){
    const src=readFileSync(join(process.argv[2],file+'.wgsl'),'utf8')
    const calls=[...src.matchAll(/return cached_region\(array<u32, (\d+)>\(([0-9u, ]+)\), start, group, step,/g)]
    assert.equal(calls.length,1,file)
    const [,size,values]=calls[0]
    const words=values.split(', ').map(x=>{
        assert.match(x,/^\d+u$/)
        return Number(x.slice(0,-1))
    })
    assert.equal(words.length,Number(size))
    console.log(`
namespace ${file}
-- WGSL SHA-256 ${createHash('sha256').update(src).digest('hex')}
def tree := ${shape}
def words : List Nat := [${words.join(', ')}]
theorem checked : check tree words = true := by decide +kernel
theorem correct (r k s t j : Nat) (hr : r < 2^(s+t)) (hk : k < 64) (hj : j ≤ 6)
    (extent : tree.depth = s+t+7) :
    let d := s+j
    let z := pair d (s+t+6) (words[d]?.getD 0) (address 32 (s+t) r s j k)
    let phase := reference (2^d) (2^(d-(tree.widths d).1)) (2^(tree.depth-d-(tree.widths d).2))
    (z.1 % 2^32, z.2 % 2^32) =
      (phase (Layer.embed r k s j (2^t)), phase (Layer.embed r (k+64) s j (2^t))) :=
  emitted tree words checked r k s t j hr hk hj extent (by decide +kernel)
#print axioms correct
end ${file}`)
}
