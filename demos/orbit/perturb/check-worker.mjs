// Exercise the actual generated transport with controlled worker events.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {retryBinding} from './retry.mjs'

const manifest=JSON.parse(readFileSync(join(process.argv[2],'perturb_reference.manifest.json')))
const source=retryBinding(manifest)
const bad=structuredClone(manifest)
bad.exports.find(e=>e.name==='explorer_retry').params.reverse()
assert.throws(()=>retryBinding(bad))
const workers=[],urls=new Set()
let revoked=0
const URL={
    createObjectURL(blob){urls.add(blob);return blob},
    revokeObjectURL(blob){assert.ok(urls.delete(blob));revoked++},
}
class Worker{
    constructor(blob){assert.ok(urls.has(blob));workers.push(this)}
    postMessage(message){this.job=message}
    terminate(){assert.ok(!this.dead);this.dead=true}
    reply(patch={}){
        const {ticket,epoch,index}=this.job
        this.onmessage({data:{ticket,epoch,index,count:19,...patch}})
    }
}
const module=new WebAssembly.Module(readFileSync(join(process.argv[2],'perturb_reference.wasm')))
const port=new Function('Worker','URL','module',source+'\nreturn retryPort(module)')(Worker,URL,module)
const a=[],b=[],epoch=2n**57n+1n
const first=port.run(a,7,epoch)
const old=workers.at(-1)
assert.equal(old.job.module,module)
const second=port.run(b,8,epoch+1n)
await assert.rejects(first,/Superseded/)
assert.ok(old.dead)
old.reply()
port.cancel(a)
workers.at(-1).reply()
assert.equal(await second,19)
const reuse=port.run(b,9,epoch+1n)
assert.equal(workers.at(-1).job.module,undefined)
workers.at(-1).reply()
assert.equal(await reuse,19)
for(const patch of [{ticket:0n},{index:8},{epoch:epoch+1n},{count:-1},{count:1.1},{count:2**32}]){
    const call=port.run(a,7,epoch)
    workers.at(-1).reply(patch)
    await assert.rejects(call,/Invalid retry reply/)
    assert.ok(workers.at(-1).dead)
}
for(const key of ['onerror','onmessageerror']){
    const call=port.run(b,8,epoch)
    workers.at(-1)[key]()
    await assert.rejects(call,/worker failed/)
}
const malformed=port.run(new Uint32Array(2),-1,epoch)
workers.at(-1).reply({lab:new Uint32Array(2),rgba:new Uint32Array(1)})
await assert.rejects(malformed,/Invalid retry reply/)
const cancel=port.run(a,7,epoch)
port.cancel(a)
await assert.rejects(cancel,/Superseded/)
const final=port.run(a,7,epoch)
port.stop('Orbit closed')
port.stop()
await assert.rejects(final,/Orbit closed/)
assert.ok(workers.every(w=>w.dead))
assert.equal(urls.size,0)
assert.equal(revoked,workers.length)
console.log({workers:workers.length,revoked})
