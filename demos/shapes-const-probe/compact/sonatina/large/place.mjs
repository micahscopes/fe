import assert from 'node:assert/strict'
import {join} from 'node:path'
import {copyFileSync,readFileSync,mkdirSync,writeFileSync} from 'node:fs'
import {layerProgram} from '../pair-program.mjs'
import {compilePair} from '../compile-pair.mjs'

const [out,emit,flag]=process.argv.slice(2)
assert.ok(!flag||flag==='--private')
const local=flag==='--private'
const trap=()=>{throw Error('unexpected host call')}
const {instance:{exports:fe}}=await WebAssembly.instantiate(readFileSync(join(out,'sona_large.wasm')),
    {env:{__fe_revert:trap,receive_input:trap,sys_wasm_log_u64:trap}})
const plan=readFileSync(join(out,'selected-plan'),'utf8')
const passes=plan.trim().split('\n').map(line=>line.split(' '))
const projections=readFileSync(join(out,'layout'),'utf8').trim().split(' ').map(Number)
assert.deepEqual(projections,Array.from({length:22},(_,d)=>fe.projection(d)))
assert.equal(fe.selected(1),(1<<10)|(1<<21))
assert.equal(passes.length,2)
// Walk actual outputs to the next layer. A private edge is possible
// exactly when each pair receives two inputs with the same owner.
function legal(word){
    const initial=Array.from({length:1024},(_,i)=>i%256)
    let owners=initial
    const slots=new Uint16Array(2048)
    for(let i=0;i<10;i++){
        if(!(word&(1<<i))){owners=initial;continue}
        const span=1<<i
        for(let j=0;j<1024;j++){
            const k=Math.floor(j/span)*2*span+j%span
            slots[k]=slots[k+span]=owners[j]
        }
        for(let j=0;j<1024;j++)if(slots[j]!==slots[j+1024])return false
        owners=slots.slice(0,1024)
    }
    return true
}
if(local){
    const valid=Array.from({length:1024},(_,i)=>i).filter(legal)
    const kept=x=>x.toString(2).replaceAll('0','').length
    const best=Math.max(...valid.map(kept))
    assert.deepEqual([2,3,4,5].map(i=>fe.local_cuts(i)),valid.filter(x=>kept(x)===best))
    console.log('valid',valid.length,'private',best)
}
for(const variant of local?[0,1,2,3,4,5]:[0,1,2,3,5,11]){
    const r=local?fe.shared_digits():variant
    const word=local?fe.local_cuts(variant):0
    assert.ok(legal(word))
    const dir=join(out,(local?'private-':'low-')+variant)
    console.log('variant',variant,'word',word.toString(2).padStart(10,'0'))
    mkdirSync(dir,{recursive:true})
    const low=fe.placement(r)
    assert.equal(low,((1<<r)-1)<<11)
    // Inverse on the producer and consumer coordinates for every slot.
    const tile=1<<11, radix=1<<r
    for(let i=0;i<tile*tile;i++){
        const x=i%tile,y=i>>>11
        const slot=((y>>>r)*tile+x)*radix+y%radix
        if(((slot>>>r)%tile)!==x || ((slot>>>(11+r))*radix+slot%radix)!==y)
            throw Error('placement mismatch')
    }
    for(const [index,[a,b,c,name]] of passes.entries()){
        const start=+a,width=+b
        assert.equal(start,index*11)
        assert.equal(width,11)
        assert.equal(name,'large-'+start+'-'+width)
        const {entry}=layerProgram(+c,0,width)
        compilePair(emit,out,join(dir,name),entry,22,start,width,1<<(width-1),
            projections.slice(start,start+width),index===0?[0,low]:[low,0],word)
    }
    writeFileSync(join(dir,'selected-plan'),plan)
}

// Check the cost model with explicit warp address sets, independently
// of the closed form in Fe. Prefer fewer load sectors on a tie.
const costs=Array.from({length:12},(_,r)=>{
    const radix=1<<r
    const sectors=f=>new Set(Array.from({length:32},(_,lane)=>f(lane)>>>3)).size
    const stores=sectors(x=>x*radix)
    const loads=sectors(y=>(y>>>r)*2048*radix+y%radix)
    return {r,stores,loads,total:stores+loads}
})
costs.sort((a,b)=>a.total-b.total||a.loads-b.loads||a.r-b.r)
const choice=fe.shared_digits()
assert.equal(choice,costs[0].r)
console.log('sector model',costs)
if(local)process.exit(0)
const chosen=join(out,'chosen')
mkdirSync(chosen,{recursive:true})
for(const file of ['params','layout'])copyFileSync(join(out,file),join(chosen,file))
for(const file of ['selected-plan',...passes.map(row=>row[3]+'.cubin')])
    copyFileSync(join(out,'low-'+choice,file),join(chosen,file))
