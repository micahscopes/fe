// Exercise the generated adapter with a controlled producer. The two
// application tests independently compare the words and WebGPU results.
import {wordBinding} from './word-binding.mjs'
import {readFileSync} from 'node:fs'
import {runInThisContext} from 'node:vm'
import assert from 'node:assert/strict'

for(const path of process.argv.slice(2)){
    const bytes=readFileSync(path)
    const manifest=JSON.parse(readFileSync(path.replace(/\.wasm$/,'.manifest.json')))
    const name=manifest.exports.some(e=>e.name==='orbit_frame')?'orbit_frame':'browser_input'
    const source=wordBinding(bytes,manifest,name)
    for(const change of [
        m=>m.module.sha256='',
        m=>m.imports.find(i=>i.name==='receive_input').type.params.pop(),
        m=>m.exports.find(e=>e.name===name).result.type='i32',
        m=>m.exports.find(e=>e.name===name).params[0].type='i32',
    ]){
        const stale=structuredClone(manifest)
        change(stale)
        assert.throws(()=>wordBinding(bytes,stale,name))
    }
    const args=manifest.exports.find(e=>e.name===name).params.map(()=>0)
    const memory=new WebAssembly.Memory({initial:1})
    let produce
    const fake={memory,[name]:()=>produce()}
    const port=runInThisContext('(()=>{'+source+';return wordPort})()')(()=>fake)
    const receive=port.imports.receive_input
    const read=()=>port[name](7,2,8,3,...args)
    assert.throws(()=>port[name](7,2,8,3,...args,0),/arity/)
    assert.throws(()=>receive(7,4,2),/range/)
    for(const fail of [
        ()=>0, ()=>read(), ()=>receive(7,4,3), ()=>receive(7,4,11),
        ()=>receive(7,4,1), ()=>receive(6,4,2), ()=>receive(7,2,2),
        ()=>receive(7,65532,2), ()=>{receive(7,4,2);return 5},
        ()=>{receive(7,4,2);receive(7,4,2);return 2},
    ]){
        produce=fail
        assert.throws(read,/Invalid input/)
    }
    for(const count of [2,5,8]){
        produce=()=>{
            const view=new Uint32Array(memory.buffer,4,count)
            view.fill(42)
            assert.equal(receive(7,4,count),1)
            view.fill(0)
            memory.grow(1)
            return count
        }
        assert.deepEqual(read(),new Uint32Array(count).fill(42))
    }
    console.log(name,'checked scope, copy, length, identity, arity and stale metadata')
}
