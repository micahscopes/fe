// Exercise the generated adapter with a controlled producer. The two
// application tests independently compare the words and WebGPU results.
import {completion as orbit} from '../orbit/perturb/reply.mjs'
import {completion as explorer} from '../shapes-const-probe/compact/reply.mjs'
import {wordBinding} from './word-binding.mjs'
import {readFileSync} from 'node:fs'
import {runInThisContext} from 'node:vm'
import assert from 'node:assert/strict'

for(const path of process.argv.slice(2)){
    const bytes=readFileSync(path)
    const manifest=JSON.parse(readFileSync(path.replace(/\.wasm$/,'.manifest.json')))
    const name=manifest.exports.some(e=>e.name==='orbit_frame')?'orbit_frame':'browser_input'
    const completion=name==='orbit_frame'?orbit:explorer
    const reply=m=>m.exports.find(e=>e.name===completion.resolver)
    const source=wordBinding(bytes,manifest,name,completion)
    await checkReadback(source,completion)
    for(const change of [
        m=>reply(m).params.splice(3,2,...reply(m).params.slice(3).reverse()),
        m=>reply(m).params[2].wasm=['i64'],
        m=>reply(m).name='stale_reply',
        m=>m.module.sha256='',
        m=>m.imports.find(i=>i.name==='receive_input').type.params.pop(),
        m=>m.exports.find(e=>e.name===name).result.type='i32',
        m=>m.exports.find(e=>e.name===name).params[0].type='i32',
    ]){
        const stale=structuredClone(manifest)
        change(stale)
        assert.throws(()=>wordBinding(bytes,stale,name,completion))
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

// Two owners can complete in either order. The same reader cannot be
// borrowed again until release, even while its submit callback is pending.
async function checkReadback(source,completion){
    const first={},second={}
    const mapped=new Set(),released=[],calls=[]
    const host={
        async GPUBuffer_mapAsync(reader){
            if(reader.fail)throw Error('map rejected')
            assert(!mapped.has(reader))
            mapped.add(reader)
        },
        GPUBuffer_getMappedRange(reader){
            assert(mapped.has(reader))
            return reader
        },
        GPUBuffer_unmap(reader){
            assert(mapped.delete(reader))
            released.push(reader)
        },
    }
    const fake={[completion.resolver](state,ticket,...args){
        assert.equal(state,ticket)
        calls.push([ticket,...args])
        return ticket+1
    }}
    const port=new Function('host',source+';return wordPort')(host)(()=>fake)
    const read=(reader,ticket,finish,submit=()=>{})=>
        port.readback(reader,ticket,1,0,4,submit,finish)
    const args=completion===orbit?[true,2n**42n+7n,7n]:[0,123,1]
    let release,expiredRange,expiredReply
    const gate=new Promise(r=>release=r)
    const firstJob=read(first,3,(reply,range)=>{
        expiredRange=range
        expiredReply=reply
        assert.equal(range(),first)
        assert.equal(reply(...args),4)
        assert.throws(()=>reply(...args),/Expired reply/)
    },()=>gate)
    await assert.rejects(read(first,5,assert.fail),/already pending/)
    await read(second,5,(reply,range)=>{
        assert.equal(range(),second)
        assert.equal(reply(...args),6)
    })
    release()
    await firstJob
    assert.deepEqual(calls,[[5,...args],[3,...args]])
    assert.throws(expiredRange,/Expired mapping/)
    assert.throws(expiredReply,/Expired reply/)
    await assert.rejects(read(first,7,()=>{}),/Incomplete map reply/)
    await assert.rejects(read(first,9,reply=>reply(0)),/arity/)
    await assert.rejects(read(first,11,()=>{throw Error('trap')}),/trap/)
    first.fail=true
    let rejected=0
    await assert.rejects(read(first,13,(_,range)=>{
        assert.equal(range,null)
        rejected++
    }),/map rejected/)
    assert.equal(rejected,1)
    assert.equal(mapped.size,0)
    assert.equal(released.length,5)
    assert.equal(released[0],second)
    assert(released.slice(1).every(reader=>reader===first))
    console.log(completion.resolver,'checked ownership, reply order, expiration and release')
}
