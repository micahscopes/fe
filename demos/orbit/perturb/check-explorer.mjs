// Compare the port with the published Fe program, including every low
// coordinate word. Source fixture is artifacts/renderer/module.wasm from
// micahscopes/fe-mandelbrot at 9409d6b3042036b5ac106adcd2467c0d108d3a77.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
const [original,candidate]=process.argv.slice(2)
const wasm=readFileSync(original)
assert.equal(createHash('sha256').update(wasm).digest('hex'),
    '37449e6eebf23e6ef1a33fb0a818aa534c962f866bca618f4a46e98e7ead0dd0')
const {instance:{exports:mb}}=await WebAssembly.instantiate(wasm,{})
const words=[]
const {instance:{exports:fe}}=await WebAssembly.instantiate(readFileSync(candidate),{env:{
    sys_wasm_log_u64:x=>words.push(Number(x)),__fe_revert(){throw Error('camera rejected input')},
}})
const bits=x=>new Uint32Array(Float32Array.of(x).buffer)[0]
const state=mb.fe_surface_initialize_v1()
fe.orbit_explorer_home()
assert.deepEqual(words,[...state.slice(0,9),...state.slice(10,12)].map(bits))
assert.equal(fe.orbit_explorer_steps(words[8]),1856)
let sizes=0,depths=0
function compare(w,h,dpr,declared=2048,device=8192){
    const old=mb.fe_surface_quality_v1(w,h,dpr,declared,declared,device,1,1,...state)
    const side=fe.orbit_explorer_side(bits(w),bits(h),bits(dpr),declared,device,0)
    assert.deepEqual([side,side],old,JSON.stringify({w,h,dpr,declared,device,old,side}))
    sizes++
}
for(const ratio of [0.75,1,1.25,1.5,2,2.625,3,4]){
    compare(390,844,ratio)
    compare(844,390,ratio)
    compare(390,844,ratio,2048,1024)
    compare(390,844,ratio,1536,0)
    for(let i=0;i<2048;i++)compare((i+0.5)/ratio,0,ratio)
}
assert.equal(fe.orbit_explorer_side(bits(390),bits(844),bits(3),2048,8192,1024),1024)
for(let e=0;e<=90;e++)for(const m of [1,1.00000012,1.5,1.99999988]){
    let z=Math.fround(m*2**-e)
    if(z<Math.fround(1e-27))continue
    const word=bits(z)
    let steps=256
    while(z<1){steps+=64;z*=2}
    assert.equal(fe.orbit_explorer_steps(word),steps)
    depths++
}
for(const bad of [0,1e-28,3.01,Infinity,NaN,-1])assert.throws(()=>fe.orbit_explorer_steps(bits(bad)))
console.log({sizes,depths,home:words.map(w=>w.toString(16)),steps:fe.orbit_explorer_steps(words[8]),magnification:state[16]})
