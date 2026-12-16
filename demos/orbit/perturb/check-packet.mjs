// Compare a new Fe packet ABI with the last published Wasm producer.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {wordBinding} from '../../webidl-catalog/word-binding.mjs'
import {runInThisContext} from 'node:vm'
async function producer(path){
    let packet
    const bytes=readFileSync(path)
    const bulk=WebAssembly.Module.imports(new WebAssembly.Module(bytes)).some(i=>i.name==='receive_input')
    const port=bulk?runInThisContext('(()=>{'+wordBinding(bytes,
        JSON.parse(readFileSync(path.replace(/\.wasm$/,'.manifest.json'))),'orbit_frame')+';return wordPort})()')(()=>fe):null
    const {instance:{exports:fe}}=await WebAssembly.instantiate(bytes,{env:{
        ...port?.imports,
        sys_wasm_log_u64:x=>packet.push(Number(x)),
        __fe_revert(){throw Error('rejected packet extent')},
    }})
    return {fe,run(name,...args){
        packet=[]
        if(port&&name==='orbit_frame'){
            const header=fe.orbit_packet_words(0)
            const data=port.orbit_frame(0,header,fe.orbit_packet_words(args[2]),fe.orbit_packet_words(1)-header,...args)
            assert.equal(packet.length,0)
            return Array.from(data)
        }
        fe[name](...args)
        return packet
    }}
}
const [current,previous]=await Promise.all(process.argv.slice(2).map(producer))
const {fe}=current
for(let count=0;count<=512;count++){
    const words=fe.orbit_packet_words(count)
    assert.equal(words,12+9*count)
    assert.equal(fe.orbit_packet_steps(words),count)
}
for(const size of [0,11,13,20,4621,4629,0xffffffff])
    assert.throws(()=>fe.orbit_packet_steps(size),/rejected packet extent/)
assert.throws(()=>fe.orbit_packet_words(513),/rejected packet extent/)
let cases=0,total=0
for(const point of [
    [0,0,0,0,0,0,0,0],
    [0,0,0,0x80000002,0,0,0,0],
    [0,0,0xc0000000,0x80000000,0,0,0x19000000,0],
    [0x01234567,0x89abcdef,0x10002468,0x80000001,0x00023456,0xcafebeef,0x20001357,0],
    [1,0,0,1,0xffffffff,0,1,0x80000000],
]){
    for(const budget of [0,1,3,128,512]){
        const view=[448,320,budget,8,...point]
        for(const [name,args] of [['orbit_frame',view],['orbit_focus',[...view,447]],['orbit_move',[...view,71,203,11]]]){
            const words=current.run(name,...args)
            assert.deepEqual(words,previous.run(name,...args))
            if(name==='orbit_frame')assert.ok(fe.orbit_packet_steps(words.length)<=budget)
            total+=words.length
            cases++
        }
    }
}
console.log({cases,total,extents:513,refusals:8})
