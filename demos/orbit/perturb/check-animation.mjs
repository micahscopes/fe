// Real camera Wasm with a deliberately adversarial one-shot frame clock.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {animationBinding} from '../../webidl-catalog/animation.mjs'

const dir=process.argv[2]
const bytes=readFileSync(join(dir,'orbit_camera.wasm'))
const manifest=JSON.parse(readFileSync(join(dir,'orbit_camera.manifest.json')))
const source=animationBinding(bytes,manifest)
for(const change of [
    m=>m.module.sha256='',
    m=>m.exports.find(e=>e.name==='orbit_tick').params.reverse(),
    m=>m.exports.find(e=>e.name==='orbit_watch_frame').params[3].type='i32',
    m=>m.imports.find(i=>i.name==='sys_wasm_log_u64').type.params.pop(),
]){
    const stale=structuredClone(manifest)
    change(stale)
    assert.throws(()=>animationBinding(bytes,stale))
}
const calls=[],cancelled=[]
let active=2n**63n+7n,handle=0
const scope={
    requestAnimationFrame(f){assert.equal(this,scope);calls.push(f);return handle},
    cancelAnimationFrame(id){assert.equal(this,scope);cancelled.push(id)},
}
const open=new Function(source+';return animationPort')()
const clock=open(scope,()=>camera,()=>active)
const {instance:{exports:camera}}=await WebAssembly.instantiate(bytes,{env:{
    ...clock.imports,__fe_revert(){throw Error('camera trap')},
}})
assert.throws(()=>clock.imports.sys_wasm_log_u64(1n),/Unexpected/)
const old=clock.sequence(active)
const pending=old()
assert.throws(old,/already pending/)
clock.sync()
assert.deepEqual(cancelled,[])
active=7n
clock.sync()
clock.sync()
assert.equal(await pending,null)
assert.equal(await old(),null)
assert.deepEqual(cancelled,[0])
const next=clock.sequence(active)
const first=next()
calls[0](100) // cancelled, same handle and same low epoch bits
calls[1](10.75)
assert.deepEqual(await first,{time:10n,progress:0})
const second=next()
calls[1](1000) // duplicate of a completed registration
calls[2](10.99)
calls[3](9.5)
calls[4](90)
assert.deepEqual(await second,{time:90n,progress:127})
const last=next()
calls[5](170)
assert.deepEqual(await last,{time:170n,progress:255})
const stale=clock.sequence(active)()
active=8n
calls[6](180)
assert.equal(await stale,null)
handle=0xffffffff
const teardown=clock.sequence(active)()
active=0n
clock.sync()
assert.equal(await teardown,null)
assert.deepEqual(cancelled,[0,0xffffffff])
calls[7](190)
active=9n
for(const invalid of [NaN,Infinity,-1,2**53]){
    const bad=clock.sequence(active)()
    calls.at(-1)(invalid)
    await assert.rejects(bad,/Invalid frame clock/)
}
scope.requestAnimationFrame=()=>{throw Error('refused')}
await assert.rejects(clock.sequence(active)(),/refused/)
console.log('Frame registration, supersession, handle reuse, stale delivery, clock and ABI controls passed')
