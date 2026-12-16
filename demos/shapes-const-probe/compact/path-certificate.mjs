// Only numbers and a candidate binary tree enter the Lean file. The
// kernel rechecks the strides and the paths independently of reconstruction.
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
const [file,trace]=process.argv.slice(2)
const bytes=readFileSync(file), raw=readFileSync(trace)
const {setup,traces}=JSON.parse(raw)
const hash=b=>createHash('sha256').update(b).digest('hex')
const trap=()=>{throw Error('unexpected host call')}
const {instance:{exports:fe}}=await WebAssembly.instantiate(bytes,{env:{
    receive_input:trap,sys_wasm_log_u64:trap,__fe_revert:trap
}})
const names=['b65536@measured','b65536@exposed','cached@measured','cached@exposed',
    'groups@measured','groups@exposed','rtx@replay','grid@measured','axes@measured','prefix@exposed']
assert.deepEqual(Object.keys(setup).sort(),[...names].sort())
assert.equal(new Set(names.map(key=>setup[key].command)).size,names.length)
const output=['import PassPaths','-- Wasm SHA-256 '+hash(bytes),'-- Trace SHA-256 '+hash(raw),
    'namespace PathPhase.Orbit','open CyclicSquare','set_option maxHeartbeats 1000000']
for(const name of names){
    const id=name.replace('@','_')
    const {command,schedule,steps}=setup[name]
    let start=0
    const cuts=steps.map(w=>{
        assert.ok(Number.isInteger(w)&&w>0&&w<=16)
        const cut=[start,w]
        start+=w
        return cut
    })
    assert.equal(start,16)
    assert.deepEqual(traces[name].map(t=>t.slice(0,2)),[...cuts,...cuts,...cuts])
    for(const x of [command,schedule])assert.equal(x>>>0,x)
    const rows=Array.from({length:16},(_,d)=>{
        const word=(i,f)=>fe.graph_word(command,schedule,d,i,f)>>>0
        return [11,12].map(f=>{
            const x=word(0,f)
            assert.ok(x>0&&x<=65536&&(x&(x-1))===0)
            assert.equal(x,word(32767,f))
            return x
        })
    })
    function tree(lo,hi){
        if(hi===lo+1)return '.pair'
        const cuts=[]
        for(let k=lo+1;k<hi;k++)
            if(rows[k][0]===2**lo&&rows[k][1]===2**(16-hi))cuts.push(k)
        assert.equal(cuts.length,1)
        const k=cuts[0]
        return '(.comp '+tree(lo,k)+' '+tree(k,hi)+')'
    }
    output.push('', '-- '+name+'  command '+command+'  schedule '+schedule,
        'def '+id+' : List (Nat × Nat) :=',
        '  ['+rows.map(([a,b])=>'('+a+','+b+')').join(', ')+']',
        'def '+id+'_tree : Tree :=','  '+tree(0,16),
        'theorem '+id+'_correct (input : I → K) (k : I) :',
        '    passes '+id+' ['+steps.join(', ')+'] 0 (buffer input) k.val = fourier input k :=',
        '  scheduled _ _ '+id+'_tree (by decide +kernel) (by decide +kernel) (by decide +kernel) input k',
        '#print axioms '+id+'_correct')
}
output.push('', '-- Refuse a valid power of two attached to the wrong cut.',
    'example : ¬ Valid (b65536_measured.set 1 (2,16384)) b65536_measured_tree := by decide +kernel',
    'end PathPhase.Orbit')
console.log(output.join('\n'))
