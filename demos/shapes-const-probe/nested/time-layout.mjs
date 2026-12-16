// Emit a self-contained DevTools function. Arguments are kernel directory,
// number of workgroups and optionally "reverse" to reverse block order.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {createHash} from 'node:crypto'
const [dir, size='1024', order='forward', original, shared]=process.argv.slice(2)
const groups=Number(size)
if(!Number.isInteger(groups)||groups<1||groups>8192||!['forward','reverse'].includes(order))
    throw Error('Expected 1..8192 groups and forward or reverse')
const height=original==='height' && !shared
if(!height && Boolean(original)!==Boolean(shared))throw Error('Supply both comparison directories')
const names=height?['fixed_round', 'four_sparse', 'five_round', 'five_sparse', 'six_round', 'six_sparse']:original?['original_ntt','shared_ntt','moving_ntt','local_ntt']:['moving_ntt','local_ntt','table_ntt','packed_ntt','fixed_ntt','moving_round','packed_round','fixed_round']
const shaders=names.map(name=>{
    const comparison={original_ntt:original,shared_ntt:shared}[name]
    const entry=comparison?'moving_ntt':name
    const code=readFileSync(join(comparison||dir,entry+'.wgsl'),'utf8')
    if(!code.includes('fn '+entry+'('))throw Error('Mismatched shader '+entry)
    return {name,code,sha256:createHash('sha256').update(code).digest('hex')}
})
const local=f=>readFileSync(new URL(f,import.meta.url),'utf8')
console.log(`async()=>{
${local('../compact/gpu-host.js')}
${local('check-prefix.js')}
const adapter=await host.GPU_requestAdapter(host.Navigator_get_gpu(navigator))
if(!adapter||adapter.info.isFallbackAdapter||!adapter.features.has('timestamp-query'))
    throw Error('Hardware timestamps required')
const d=await host.GPUAdapter_requestDevice(adapter,{requiredFeatures:['timestamp-query']})
const groups=${groups}, order=${JSON.stringify(order)}
const shaders=${JSON.stringify(shaders)}
try {
    host.GPUDevice_pushErrorScope(d,'validation')
    const n=128*groups, bytes=n*4
    const queue=host.GPUDevice_get_queue(d), U=GPUBufferUsage
    const buffer=(size,usage)=>host.GPUDevice_createBuffer(d,host.GPUBufferDescriptor_make_size_usage(size,usage))
    const src=buffer(bytes,U.STORAGE|U.COPY_DST)
    const dst=buffer(bytes+4,U.STORAGE|U.COPY_SRC|U.COPY_DST)
    const flag=buffer(4,U.STORAGE|U.COPY_SRC|U.COPY_DST)
    const read=buffer(bytes+24,U.MAP_READ|U.COPY_DST)
    const queries=d.createQuerySet({type:'timestamp',count:2})
    const resolve=buffer(16,U.QUERY_RESOLVE|U.COPY_SRC)
    const input=Uint32Array.from({length:n},(_,i)=>Math.imul(i+1,2654435761))
    const poison=new Uint32Array(n+1).fill(0xdeadbeef)
    const expected=[sixteenReference,prefixReference].map(oracle=>{
        const out=new Uint32Array(n)
        for(let i=0;i<n;i+=128)out.set(oracle(input.subarray(i,i+128)),i)
        return out
    })
    const pipelines=await Promise.all(shaders.map(async ({code})=>{
        const mod=host.GPUDevice_createShaderModule(d,host.GPUShaderModuleDescriptor_make_code(code))
        const stage=host.GPUProgrammableStage_make_module_entryPoint(mod,'main')
        const pipe=await host.GPUDevice_createComputePipelineAsync(d,
            host.GPUComputePipelineDescriptor_make_layout_compute('auto',stage))
        const bind=(i,bs)=>host.GPUDevice_createBindGroup(d,host.GPUBindGroupDescriptor_make_layout_entries(
            host.GPUComputePipeline_getBindGroupLayout(pipe,i),bs.map((b,j)=>
                host.GPUBindGroupEntry_make_binding_resource(j,host.GPUBufferBinding_make_buffer(b)))))
        return [pipe,bind(0,[src,dst]),bind(1,[flag])]
    }))
    const setupError=await host.GPUDevice_popErrorScope(d)
    if(setupError)throw Error(setupError.message)
    const samples=[]
    // Every variant occupies every position twice, with reversed neighbors.
    for(let block=-2;block<2*shaders.length;block++){
        const ids=shaders.map((_,i)=>(i+Math.floor(Math.max(0,block)/2))%shaders.length)
        if((block%2!==0)!==(order==='reverse'))ids.reverse()
        for(const id of ids){
            const [pipe,io,status]=pipelines[id], name=shaders[id].name
            const want=expected[name.endsWith('_ntt')?0:1]
            host.GPUDevice_pushErrorScope(d,'validation')
            host.GPUQueue_writeBuffer(queue,dst,0,poison)
            host.GPUQueue_writeBuffer(queue,flag,0,new Uint32Array(1))
            const t=performance.now()
            host.GPUQueue_writeBuffer(queue,src,0,input)
            const enc=host.GPUDevice_createCommandEncoder(d)
            const pass=host.GPUCommandEncoder_beginComputePass(enc,{timestampWrites:{
                querySet:queries,beginningOfPassWriteIndex:0,endOfPassWriteIndex:1}})
            host.GPUComputePassEncoder_setPipeline(pass,pipe)
            host.GPUComputePassEncoder_setBindGroup(pass,0,io)
            host.GPUComputePassEncoder_setBindGroup(pass,1,status)
            host.GPUComputePassEncoder_dispatchWorkgroups(pass,groups)
            host.GPUComputePassEncoder_end(pass)
            enc.resolveQuerySet(queries,0,2,resolve,0)
            host.GPUCommandEncoder_copyBufferToBuffer(enc,resolve,0,read,0,16)
            host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,0,read,16,bytes+4)
            host.GPUCommandEncoder_copyBufferToBuffer(enc,flag,0,read,bytes+20,4)
            host.GPUQueue_submit(queue,[host.GPUCommandEncoder_finish(enc)])
            await host.GPUBuffer_mapAsync(read,GPUMapMode.READ)
            const ms=performance.now()-t
            const error=await host.GPUDevice_popErrorScope(d)
            if(error)throw Error(error.message)
            const mapped=host.GPUBuffer_getMappedRange(read)
            const [start,end]=new BigUint64Array(mapped,0,2)
            const words=new Uint32Array(mapped,16)
            if(end<=start||words[n]!==0xdeadbeef||words[n+1]!==0)throw Error('Invalid '+name)
            for(let i=0;i<n;i++)if(words[i]!==want[i])throw Error(name+' mismatch '+i)
            host.GPUBuffer_unmap(read)
            if(block>=0)samples.push([block,name,Number(end-start),ms])
        }
    }
    queries.destroy()
    return {vendor:adapter.info.vendor,architecture:adapter.info.architecture,groups,order,
        shaders:shaders.map(({name,sha256})=>[name,sha256]),samples}
} finally {host.GPUDevice_destroy(d)}
}`)
