import {completion} from './reply.mjs'
// Run the page transport and its real Fe exports against a controllable
// WebGPU host. No GPU or timing assumptions are needed for these failures.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {wordBinding} from '../../webidl-catalog/word-binding.mjs'

const dir=process.argv[2]
const wasm=readFileSync(join(dir,'perturb_reference.wasm'))
const manifest=JSON.parse(readFileSync(join(dir,'perturb_reference.manifest.json')))
const source=wordBinding(wasm,manifest,'orbit_frame',completion)+'\n'+readFileSync(new URL('frame.js',import.meta.url),'utf8')
const open=new Function('host','navigator','GPUBufferUsage','GPUMapMode',source+'\nreturn openOrbit')
const view=[1,1,1,8,0,0,0,0,0,0,0,0]
const epoch=(1n<<42n)+7n
for(const failure of ['compile','alloc1','alloc2','alloc3','alloc4','write','submit','validation',
    'reject','range','fault','late','late-reject','success','reverse',
    'blur-alloc5','blur-alloc7','blur-reject','blur-range','blur-late','blur-success']){
    let scopes=0,created=0,deviceClosed=0,unmapped=0,copies=0,active=epoch
    const owned=new Set(),mapped=new Set()
    const order=[]
    const blur=failure.startsWith('blur-')
    const stage=failure.replace(/^blur-/,'')
    const fail=key=>{if(stage===key)throw Error(key)}
    const size=blur?8:12
    let resume
    const gate=new Promise(resolve=>{resume=resolve})
    const host=new Proxy({
        GPU_requestAdapter:()=>({info:{}}),
        GPUDevice_pushErrorScope(){scopes++},
        GPUDevice_popErrorScope(){
            assert.equal(scopes--,1)
            if(created&&failure==='validation')return {message:'validation'}
        },
        GPUDevice_createComputePipelineAsync(){fail('compile');return {}},
        GPUDevice_destroy(){deviceClosed++},
        GPUDevice_createBuffer(){
            fail('alloc'+(created+1))
            const buffer={id:++created}
            owned.add(buffer)
            return buffer
        },
        GPUBuffer_destroy(b){
            assert.ok(!mapped.has(b))
            assert.ok(owned.delete(b),'double destroy')
        },
        GPUQueue_writeBuffer(){fail('write')},
        GPUQueue_submit(){fail('submit')},
        async GPUBuffer_mapAsync(b,mode,offset,length){
            assert.ok(owned.has(b))
            assert.deepEqual([mode,offset,length],[1,0,size])
            if(stage.startsWith('late'))active=7n
            if(stage==='reverse'){
                if(b.id===4)await gate
                else {active=7n;resume()}
            }
            await Promise.resolve()
            fail('reject')
            fail('late-reject')
            mapped.add(b)
            order.push(b.id)
        },
        GPUBuffer_getMappedRange(b,offset,length){
            assert.ok(mapped.has(b))
            assert.deepEqual([offset,length],[0,size])
            copies++
            fail('range')
            if(blur)return Uint32Array.of(42,0).buffer
            return Uint32Array.of(0,0xdeadbeef,+(failure==='fault')).buffer
        },
        GPUBuffer_unmap(b){
            assert.ok(mapped.delete(b),'unmap without ownership')
            unmapped++
        },
    },{get:(obj,key)=>obj[key]??(()=>({}))})
    const start=open(host,{}, {STORAGE:1,COPY_SRC:2,COPY_DST:4,MAP_READ:8},{READ:1})
    if(failure==='compile')await assert.rejects(start(wasm,''),/compile/)
    else{
        const orbit=await start(wasm,'',blur?['','','']:[])
        try{
            if(stage==='reverse'){
                const stale=orbit.submit(view,epoch,0,()=>{},()=>active)
                const current=orbit.submit(view,7n,0,()=>{},()=>active)
                await Promise.all([assert.rejects(stale,/Superseded/),assert.doesNotReject(current)])
            }else{
                const fx=blur?orbit.transition(epoch,()=>active):null
                try{
                    const job=blur?fx.blur(1,1,Uint32Array.of(42)):orbit.submit(view,epoch,0,()=>{},()=>active)
                    if(stage==='success'){
                        const result=await job
                        assert.equal(blur?result[0]:result.epoch,blur?42:epoch)
                    }else await assert.rejects(job,stage==='late'?/Superseded/:stage==='fault'?/GPU fault/:new RegExp(stage))
                }finally{fx?.close();fx?.close()}
            }
        }finally{orbit.close()}
    }
    if(stage==="reverse")assert.deepEqual(order,[8,4])
    assert.equal(unmapped,stage==='reverse'?2:+['late','range','fault','success'].includes(stage))
    assert.equal(copies,+['range','fault','success','reverse'].includes(stage))
    assert.deepEqual([scopes,owned.size,mapped.size,deviceClosed],[0,0,0,1])
    console.log(failure,{created,unmapped,copies})
}

// The camera can be attached while compilation is pending. A second
// request shares the same pipeline. Disposal rejects a late completion.
for(const cancel of [false,true]){
    let outstanding=0,closed=0,compiles=0,release
    const callbacks=[]
    const host=new Proxy({
        GPU_requestAdapter:()=>({info:{}}),
        GPUDevice_createComputePipelineAsync(){
            assert.equal(++outstanding,1)
            compiles++
            return new Promise(resolve=>{release=()=>{outstanding--;resolve({})}})
        },
        GPUDevice_destroy(){closed++},
    },{get:(obj,key)=>obj[key]??(()=>undefined)})
    const start=open(host,{}, {},{})
    const orbit=await start(wasm,'',['','',''],true)
    assert.equal(compiles,0)
    const progress=(i,n,name)=>callbacks.push([i,n,name])
    const first=orbit.prepare(1,progress),second=orbit.prepare(1,progress)
    assert.equal(compiles,1)
    if(cancel)orbit.close()
    release()
    if(cancel)await Promise.all([assert.rejects(first,/closed/),assert.rejects(second,/closed/)])
    else{
        await Promise.all([first,second])
        await orbit.prepare(1,progress)
        assert.equal(compiles,1)
        for(const n of [2,3,4]){
            const next=orbit.prepare(n,progress)
            release()
            await next
        }
        assert.equal(compiles,4)
    }
    assert.deepEqual(callbacks.map(([i])=>i),cancel?[1]:[1,2,3,4])
    orbit.close()
    assert.equal(closed,1)
    assert.equal(outstanding,0)
}
