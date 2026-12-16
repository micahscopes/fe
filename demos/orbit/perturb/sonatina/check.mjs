// Compare portable Wasm and the checked WebGPU ABI with one independent oracle.
import {readFileSync,writeFileSync} from 'node:fs'
import {join} from 'node:path'
import assert from 'node:assert/strict'
const [dir,entry]=process.argv.slice(2)
const cases={
    orbit_product(x){
        const n=BigInt(x)*BigInt(x&65535)*3n
        return n>0xffffffffn?[17,0]:[0,Number(n)]
    },
    orbit_norm(x){
        const a=x>>>16,b=x&65535
        if(Math.max(a,b)>25000||!(a||b))return [1,0]
        const t=Math.max(a,b)+Math.floor(3*Math.min(a,b)/8)
        return [0,Math.ceil((a*a+b*b+t*t)/(2*t))]
    },
    orbit_order(x){
        if(x===0xffffffff)return [1,0]
        if(!x)return [18,0]
        if(x===1)return [17,0]
        return [0,Math.floor(0xffffffff/x)+1]
    },
}
const edges=[0,1,2,3,0xffffffff,0x80000000,0x7fffffff,65536,25000,25001,25000*65537,25001*65536,37837,37838,65535,65537,0xffff0000,0xffff0001,0xffff0002]
const input=Uint32Array.from({length:4097},(_,i)=>i<edges.length?edges[i]:i%2?Math.imul(0x9e3779b9,i):Math.imul(0x9e3779b9,i)&(entry==='orbit_norm'?0x3fff3fff:0x7fff))
const oracle=Array.from(input,cases[entry])
const trap=Symbol('panic')
let reason
const {instance}=await WebAssembly.instantiate(readFileSync(join(dir,'sona_orbit.wasm')),{env:{
    __fe_revert(ptr,n){reason=new Uint8Array(instance.exports.memory.buffer,ptr,n).slice();throw trap},
    receive_input(){throw Error('Unexpected input')},sys_wasm_log_u64(){throw Error('Unexpected log')},
}})
for(const [i,x] of input.entries()){
    const [code,result]=oracle[i]
    if(!code)assert.equal(instance.exports[entry](x)>>>0,result)
    else {
        assert.throws(()=>instance.exports[entry](x),err=>err===trap)
        const expected=new Uint8Array(36)
        expected.set([78,72,123,113])
        expected[35]=code
        assert.deepEqual(reason,expected)
    }
}
console.error(entry,'Wasm matched',input.length,'inputs')
// Native replay consumes the identical oracle, including failed lanes.
const rows=Buffer.alloc(12*input.length)
for(const [i,x] of input.entries()){
    rows.writeUInt32LE(x,12*i)
    rows.writeUInt32LE(oracle[i][0],12*i+4)
    rows.writeUInt32LE(oracle[i][1],12*i+8)
}
writeFileSync(join(dir,entry+'.cases'),rows)
const local=path=>readFileSync(new URL('../../../shapes-const-probe/compact/'+path,import.meta.url),'utf8')
const code=readFileSync(join(dir,entry+'.wgsl'),'utf8')
console.log(`async()=>{
${local('gpu-host.js')}
${local('sonatina/record-map.mjs').replace('export ','')}
const input=Uint32Array.from(${JSON.stringify([...input])}),expected=${JSON.stringify(oracle)}
return checkRecords(${JSON.stringify(code)},input,input.length,1,words=>{
    for(let i=0;i<input.length;i++)if(!expected[i][0]&&words[i]!==expected[i][1])throw Error('Bad value '+i)
    return input.length
},Uint32Array.from(expected,x=>x[0]))
}`)
