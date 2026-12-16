// Exercise the actual camera Wasm boundary, including maximum u64 time.
// Arguments following the module are target microseconds and subdivision cap.
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
const [file,target,subdivisions]=process.argv.slice(2)
const {instance:{exports:camera}}=await WebAssembly.instantiate(readFileSync(file),{
    env:{sys_wasm_log_u64(){throw Error('Unexpected animation command')},__fe_revert(){throw Error('camera trap')}},
})
const t=BigInt(target),pieces=Number(subdivisions)
const times=[1n,t/2n-1n,t/2n,t/2n+1n,t-1n,t,t+1n,2n*t-1n,2n*t,2n*t+1n,2n**64n-1n]
let checks=0
for(const cap of [1,2,3,15,16,17,80,81,160,320,4096]){
    const floor=Math.ceil(cap/pieces)
    for(let rows=1;rows<=cap;rows++){
        let previous=Infinity
        for(const elapsed of times){
            const next=camera.orbit_gpu_rows(rows,elapsed,cap)
            assert.ok(next>=floor&&next<=cap&&next<=previous)
            if(elapsed===t)assert.equal(next,Math.max(rows,floor))
            previous=next
            checks++
        }
    }
}
console.log(checks,'bounded and monotone pacing checks')
