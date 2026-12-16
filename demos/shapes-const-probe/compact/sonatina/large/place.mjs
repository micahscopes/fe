import assert from 'node:assert/strict'
import {join} from 'node:path'
import {copyFileSync,readFileSync,mkdirSync,writeFileSync} from 'node:fs'
import {layerProgram} from '../pair-program.mjs'
import {compilePair} from '../compile-pair.mjs'

const [out,emit]=process.argv.slice(2)
const trap=()=>{throw Error('unexpected host call')}
const {instance:{exports:fe}}=await WebAssembly.instantiate(readFileSync(join(out,'sona_large.wasm')),
    {env:{__fe_revert:trap,receive_input:trap,sys_wasm_log_u64:trap}})
const plan=readFileSync(join(out,'selected-plan'),'utf8')
const passes=plan.trim().split('\n').map(line=>line.split(' '))
const projections=readFileSync(join(out,'layout'),'utf8').trim().split(' ').map(Number)
assert.deepEqual(projections,Array.from({length:22},(_,d)=>fe.projection(d)))
assert.equal(fe.selected(1),(1<<10)|(1<<21))
assert.equal(passes.length,2)
for(const r of [0,1,2,3,5,11]){
    const dir=join(out,'low-'+r)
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
            projections.slice(start,start+width),index===0?[0,low]:[low,0])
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
const chosen=join(out,'chosen')
mkdirSync(chosen,{recursive:true})
for(const file of ['params','layout'])copyFileSync(join(out,file),join(chosen,file))
for(const file of ['selected-plan',...passes.map(row=>row[3]+'.cubin')])
    copyFileSync(join(out,'low-'+choice,file),join(chosen,file))
