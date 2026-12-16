// A whole-frame differential test. The reference is a separate render.
// No reference result is ever submitted to the candidate GPU device.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {load} from '../home-oracle.mjs'
import assert from 'node:assert/strict'
const dir=process.argv[2]
const {req,indices}=JSON.parse(readFileSync(new URL('./camera-1000.json',import.meta.url)))
const capture=readFileSync(new URL('./rate.js',import.meta.url),'utf8')
const {api}=await load(dir,'sona_orbit')
const exact=indices.map(i=>{
    assert.equal(api.orbit_view(i,...req)>>>0,0xffffffff)
    const sample=api.orbit_refined(i,...req)>>>0
    assert.notEqual(sample,0xffffffff)
    assert.equal(sample,api.orbit_repair(i,...req)>>>0)
    return [i,sample]
})
if(process.env.CASES_ONLY){
    console.error(exact)
    process.exit(0)
}
const code=readFileSync(join(dir,'orbit_refined.wgsl'),'utf8')
async function run(code,req,exact,capture){
    const reference=await capture('capture')
    const width=2048,n=1082*width,offset=483*width
    for(const [index,word] of exact){
        if(reference[index-offset]!==0xffffffff)throw Error('Changed camera or reference')
        reference[index-offset]=word
    }
    if(reference.includes(0xffffffff))throw Error('Unexpected unresolved reference')
    const adapter=await navigator.gpu.requestAdapter()
    const d=await adapter.requestDevice({requiredFeatures:['timestamp-query']})
    try{
        const U=GPUBufferUsage,bytes=n*4
        const make=(size,usage)=>d.createBuffer({size,usage})
        const src=make(bytes,U.STORAGE|U.COPY_DST)
        const params=make(req.length*4,U.STORAGE|U.COPY_DST)
        const dst=make(bytes,U.STORAGE|U.COPY_SRC)
        const faults=make(bytes,U.STORAGE|U.COPY_SRC|U.COPY_DST)
        const q=d.queue
        q.writeBuffer(src,0,Uint32Array.from({length:n},(_,i)=>i+offset))
        q.writeBuffer(params,0,Uint32Array.from(req))
        q.writeBuffer(faults,0,new Uint32Array(n).fill(0xffffffff))
        const start=performance.now()
        const pipe=await d.createComputePipelineAsync({layout:'auto',compute:{module:d.createShaderModule({code})}})
        const ready=performance.now()
        // Bounded submissions. Use disjoint buffer slices and read only
        // after the entire frame. No per-chunk CPU colouring or repairs.
        const chunk=16384,count=Math.ceil(n/chunk)
        const querySet=d.createQuerySet({type:'timestamp',count:count*2})
        const times=make(count*16,U.QUERY_RESOLVE|U.COPY_SRC)
        const read=make(2*bytes+count*16,U.MAP_READ|U.COPY_DST)
        for(let i=0;i<count;i++){
            const first=i*chunk,len=Math.min(n-first,chunk)
            const entries=[src,dst,faults,params].map((buffer,binding)=>({
                binding,resource:binding===3?{buffer}:{buffer,offset:4*first,size:4*len}}))
            const group=d.createBindGroup({layout:pipe.getBindGroupLayout(0),entries})
            const enc=d.createCommandEncoder()
            const pass=enc.beginComputePass({timestampWrites:{querySet,
                beginningOfPassWriteIndex:2*i,endOfPassWriteIndex:2*i+1}})
            pass.setPipeline(pipe)
            pass.setBindGroup(0,group)
            pass.dispatchWorkgroups(Math.ceil(len/16))
            pass.end()
            q.submit([enc.finish()])
            if(i%4===3)await q.onSubmittedWorkDone()
        }
        const enc=d.createCommandEncoder()
        enc.resolveQuerySet(querySet,0,count*2,times,0)
        enc.copyBufferToBuffer(dst,0,read,0,bytes)
        enc.copyBufferToBuffer(faults,0,read,bytes,bytes)
        enc.copyBufferToBuffer(times,0,read,bytes*2,count*16)
        q.submit([enc.finish()])
        await read.mapAsync(GPUMapMode.READ)
        const end=performance.now(),data=read.getMappedRange()
        const words=new Uint32Array(data,0,n*2)
        const timestamps=new BigUint64Array(data,bytes*2)
        let ns=0n
        for(let i=0;i<count;i++)ns+=timestamps[2*i+1]-timestamps[2*i]
        for(let i=0;i<n;i++){
            if(words[n+i])throw Error('Shader fault '+words[n+i]+' at '+(i+offset))
            if(words[i]!==reference[i])throw Error('Mismatch '+(i+offset)+' got '+words[i]+' expected '+reference[i])
        }
        return {pixels:n,compileMs:ready-start,gpuMs:Number(ns)/1e6,throughReadbackMs:end-ready}
    }finally{d.destroy()}
}
console.log(`async()=> (${run})(${JSON.stringify(code)},${JSON.stringify(req)},${JSON.stringify(exact)},(${capture}))`)
