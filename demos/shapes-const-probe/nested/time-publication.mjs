// Run the emitted function in a WebGPU context. In the cut case the
// observer checks the entire first result before the resume is submitted.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {createHash} from 'node:crypto'
const [dir,order='forward']=process.argv.slice(2)
const entries=['scan_saved','scan_boundary','scan_resume']
const code=entries.map(name=>readFileSync(join(dir,name+'.wgsl'),'utf8'))
const hashes=code.map(source=>createHash('sha256').update(source).digest('hex'))
if(order==='hashes'){console.log(JSON.stringify(hashes));process.exit(0)}
if(!['forward','reverse'].includes(order))throw Error('Unknown order')
console.log(`async()=>{
${readFileSync(new URL('../compact/gpu-host.js',import.meta.url),'utf8')}
const code=${JSON.stringify(code)}, hashes=${JSON.stringify(hashes)}, order='${order}'
const adapter=await host.GPU_requestAdapter(host.Navigator_get_gpu(navigator))
if(!adapter||adapter.info.isFallbackAdapter||!adapter.features.has('timestamp-query'))
    throw Error('Hardware timestamps required')
const d=await host.GPUAdapter_requestDevice(adapter,{requiredFeatures:['timestamp-query']})
try{
    host.GPUDevice_pushErrorScope(d,'validation')
    const rows=4096, guard=0xdeadbeef
    const queue=host.GPUDevice_get_queue(d), U=GPUBufferUsage
    const buffer=(bytes,usage)=>host.GPUDevice_createBuffer(d,host.GPUBufferDescriptor_make_size_usage(bytes,usage))
    const data=n=>buffer(n*4,U.STORAGE|U.COPY_DST|U.COPY_SRC)
    const src=data(16*rows), block=data(16*rows+1), full=data(17*rows+1), both=data(33*rows+1)
    const flag=data(1), read=buffer(33*rows*4+24,U.MAP_READ|U.COPY_DST)
    const queries=d.createQuerySet({type:'timestamp',count:2}), resolve=buffer(16,U.QUERY_RESOLVE|U.COPY_SRC)
    const outputs=[both,block,full], lengths=[33,16,17].map(n=>n*rows)
    const poison=lengths.map(n=>new Uint32Array(n+1).fill(guard))
    const pipelines=await Promise.all(code.map(async (source,i)=>{
        const mod=host.GPUDevice_createShaderModule(d,host.GPUShaderModuleDescriptor_make_code(source))
        const stage=host.GPUProgrammableStage_make_module_entryPoint(mod,'main')
        const pipe=await host.GPUDevice_createComputePipelineAsync(d,
            host.GPUComputePipelineDescriptor_make_layout_compute('auto',stage))
        const bind=(k,bs)=>host.GPUDevice_createBindGroup(d,host.GPUBindGroupDescriptor_make_layout_entries(
            host.GPUComputePipeline_getBindGroupLayout(pipe,k),bs.map((b,j)=>
                host.GPUBindGroupEntry_make_binding_resource(j,host.GPUBufferBinding_make_buffer(b)))))
        return [pipe,bind(0,[i===2?block:src,outputs[i]]),bind(1,[flag])]
    }))
    const setup=await host.GPUDevice_popErrorScope(d)
    if(setup)throw Error(setup.message)
    // Recover each affine map by evaluating at zero and one.
    const fixtures=[0,1,2].map(seed=>{
        const xs=Uint32Array.from({length:rows*16},(_,i)=>Math.imul(i+seed+1,2654435761)^Math.imul(i+1,seed*71))
        xs.set([0x10002,0x10003])
        xs.fill(0xffffffff,16,32)
        const expect=lengths.map(n=>new Uint32Array(n))
        const pack=(z,o)=>((z<<16)|((o-z)&65535))>>>0
        for(let row=0;row<rows;row++){
            let z=0,o=1,a=0,b=1
            expect[2][17*row]=1
            for(let j=0;j<16;j++){
                if(!(j%4)){a=0;b=1}
                const word=xs[row*16+j], f=x=>(Math.imul(x,word)+(word>>>16))&65535
                z=f(z);o=f(o);a=f(a);b=f(b)
                expect[1][16*row+j]=pack(a,b)
                expect[2][17*row+j+1]=pack(z,o)
            }
            expect[0].set(expect[2].subarray(17*row,17*row+17),33*row)
            expect[0].set(expect[1].subarray(16*row,16*row+16),33*row+17)
        }
        return {xs,expect}
    })
    async function dispatch(i,want){
        const [pipe,io,status]=pipelines[i], n=lengths[i]
        host.GPUQueue_writeBuffer(queue,flag,0,new Uint32Array(1))
        const enc=host.GPUDevice_createCommandEncoder(d)
        const pass=host.GPUCommandEncoder_beginComputePass(enc,{timestampWrites:{
            querySet:queries,beginningOfPassWriteIndex:0,endOfPassWriteIndex:1}})
        host.GPUComputePassEncoder_setPipeline(pass,pipe)
        host.GPUComputePassEncoder_setBindGroup(pass,0,io)
        host.GPUComputePassEncoder_setBindGroup(pass,1,status)
        host.GPUComputePassEncoder_dispatchWorkgroups(pass,rows/64)
        host.GPUComputePassEncoder_end(pass)
        enc.resolveQuerySet(queries,0,2,resolve,0)
        host.GPUCommandEncoder_copyBufferToBuffer(enc,resolve,0,read,0,16)
        host.GPUCommandEncoder_copyBufferToBuffer(enc,outputs[i],0,read,16,4*n+4)
        host.GPUCommandEncoder_copyBufferToBuffer(enc,flag,0,read,20+4*n,4)
        host.GPUQueue_submit(queue,[host.GPUCommandEncoder_finish(enc)])
        await host.GPUBuffer_mapAsync(read,GPUMapMode.READ)
        const mapped=host.GPUBuffer_getMappedRange(read)
        const [start,end]=new BigUint64Array(mapped,0,2)
        const result=new Uint32Array(mapped,16)
        if(end<=start||result[n]!==guard||result[n+1]!==0)throw Error('Invalid pass '+i)
        for(let j=0;j<n;j++)if(result[j]!==want[j])throw Error('Pass '+i+' word '+j)
        host.GPUBuffer_unmap(read)
        return Number(end-start)
    }
    const samples=[]
    for(let r=0;r<=24;r++){
        const {xs,expect}=fixtures[r%3]
        const routes=[[0],[1,2]]
        if(!!(r%2)!==(order==='reverse'))routes.reverse()
        for(const route of routes){
            host.GPUDevice_pushErrorScope(d,'validation')
            for(const i of route)host.GPUQueue_writeBuffer(queue,outputs[i],0,poison[i])
            const ns=[], start=performance.now()
            host.GPUQueue_writeBuffer(queue,src,0,xs)
            for(const i of route)ns.push(await dispatch(i,expect[i]))
            const ms=performance.now()-start
            const error=await host.GPUDevice_popErrorScope(d)
            if(error)throw Error(error.message)
            samples.push({r,route,ns,ms})
        }
    }
    queries.destroy()
    return {vendor:adapter.info.vendor,architecture:adapter.info.architecture,rows,order,hashes,samples}
}finally{host.GPUDevice_destroy(d)}
}`)
