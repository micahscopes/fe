// Run with the nested Wasm file. Time allocation, upload, Fe and output
// transfer. Check every result by independent modular multiplication.
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
let output, used
const {instance:{exports:fe}}=await WebAssembly.instantiate(readFileSync(process.argv[2]),{env:{
    __fe_revert(){throw Error('Fe trap')},
    sys_wasm_log_u64(x){output[used++]=Number(x)}
}})
const names=['batch_cpu','direct_cpu']
const p=2013265921n
for(const rows of [1,64,1024]){
    const input=Uint32Array.from({length:16*rows},(_,i)=>
        i%47===31?0:(Math.imul(i+1,2654435761)^(i>>3))>>>0)
    input.set([0,Number(p),0xffffffff])
    output=new Uint32Array(input.length)
    for(let round=0;round<12;round++){
        for(let k=0;k<2;k++){
            const name=names[(round+k)%2]
            used=0
            const before=performance.now()
            const mark=fe.arena_mark()
            const ptr=fe.alloc(input.byteLength)>>>0
            new Uint32Array(fe.memory.buffer,ptr,input.length).set(input)
            const result=fe[name](ptr,input.byteLength)
            fe.arena_release(mark)
            const ms=performance.now()-before
            assert.equal(result,0)
            assert.equal(used,input.length)
            for(let i=0;i<used;i++){
                const x=BigInt(input[i])%p, y=BigInt(output[i])
                assert(y<p)
                if(x===0n)assert.equal(y,0n)
                else assert.equal(x*y%p,1n)
            }
            if(round>=2)console.log(name,rows,round,ms)
        }
    }
}
