// Emit a browser check for the Rust oracle and Fe kernels exported by
// FE_GPU_OUT_DIR under cargo test -p fe-gpu --test sphincs_permutation.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {createHash} from 'node:crypto'
const [dir,entry]=process.argv.slice(2)
if(!['observed_rounds','observed_chains'].includes(entry))throw Error('entry')
const code=readFileSync(join(dir,entry+'.wgsl'),'utf8')
const cases=JSON.parse(readFileSync(join(dir,entry+'.json'),'utf8'))
const rounds=entry==='observed_rounds', header=rounds?3:10, bank=rounds?100:10
if(cases.length!==(rounds?46:28))throw Error('incomplete fixture')
for(const [i,[input,output]] of cases.entries()){
    if(input.length!==header+bank||output.length!==5*bank/2||input[0]!==2||
       input[rounds?1:9]!==1+(i>>1)||(i%2===0)!==(input[2]===0))throw Error('frame '+i)
}
console.log(`async()=>{
${readFileSync(new URL('../../shapes-const-probe/compact/gpu-host.js',import.meta.url),'utf8')}
const code=${JSON.stringify(code)}, cases=${JSON.stringify(cases)}
const adapter=await host.GPU_requestAdapter(host.Navigator_get_gpu(navigator))
if(!adapter||adapter.info.isFallbackAdapter)throw Error('hardware required')
const d=await host.GPUAdapter_requestDevice(adapter,{})
try{
    host.GPUDevice_pushErrorScope(d,'validation')
    const queue=host.GPUDevice_get_queue(d),U=GPUBufferUsage
    const buffer=(bytes,usage)=>host.GPUDevice_createBuffer(d,host.GPUBufferDescriptor_make_size_usage(bytes,usage))
    const storage=n=>buffer(4*n,U.STORAGE|U.COPY_DST|U.COPY_SRC)
    const n=cases[0][1].length,src=storage(cases[0][0].length),dst=storage(n),flag=storage(1)
    const read=buffer(4*n+4,U.MAP_READ|U.COPY_DST)
    const mod=host.GPUDevice_createShaderModule(d,host.GPUShaderModuleDescriptor_make_code(code))
    const stage=host.GPUProgrammableStage_make_module_entryPoint(mod,'main')
    const pipe=await host.GPUDevice_createComputePipelineAsync(d,
        host.GPUComputePipelineDescriptor_make_layout_compute('auto',stage))
    const bind=(k,bs)=>host.GPUDevice_createBindGroup(d,host.GPUBindGroupDescriptor_make_layout_entries(
        host.GPUComputePipeline_getBindGroupLayout(pipe,k),bs.map((b,j)=>
            host.GPUBindGroupEntry_make_binding_resource(j,host.GPUBufferBinding_make_buffer(b)))))
    const data=bind(0,[src,dst]),status=bind(1,[flag])
    const setup=await host.GPUDevice_popErrorScope(d)
    if(setup)throw Error(setup.message)
    for(const [i,[input,expected]] of cases.entries()){
        host.GPUDevice_pushErrorScope(d,'validation')
        host.GPUQueue_writeBuffer(queue,flag,0,new Uint32Array(1))
        if(i%2===0)host.GPUQueue_writeBuffer(queue,dst,0,new Uint32Array(n).fill(0xdeadbeef))
        host.GPUQueue_writeBuffer(queue,src,0,new Uint32Array(i%2?input.slice(0,${header}):input))
        const enc=host.GPUDevice_createCommandEncoder(d)
        if(i%2)host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,0,src,${4*header},${4*bank})
        const pass=host.GPUCommandEncoder_beginComputePass(enc)
        host.GPUComputePassEncoder_setPipeline(pass,pipe)
        host.GPUComputePassEncoder_setBindGroup(pass,0,data)
        host.GPUComputePassEncoder_setBindGroup(pass,1,status)
        host.GPUComputePassEncoder_dispatchWorkgroups(pass,1)
        host.GPUComputePassEncoder_end(pass)
        host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,0,read,0,n*4)
        host.GPUCommandEncoder_copyBufferToBuffer(enc,flag,0,read,n*4,4)
        host.GPUQueue_submit(queue,[host.GPUCommandEncoder_finish(enc)])
        await host.GPUBuffer_mapAsync(read,GPUMapMode.READ)
        const actual=new Uint32Array(host.GPUBuffer_getMappedRange(read))
        const bad=expected.findIndex((x,j)=>x!==actual[j])
        if(bad!==-1||actual[n])throw Error('frame '+i+' mismatch '+bad+' status '+actual[n])
        host.GPUBuffer_unmap(read)
        const error=await host.GPUDevice_popErrorScope(d)
        if(error)throw Error(error.message)
    }
    return {entry:'${entry}',sha256:'${createHash('sha256').update(code).digest('hex')}',
        vendor:adapter.info.vendor,architecture:adapter.info.architecture,dispatches:cases.length,words:n*cases.length}
}finally{host.GPUDevice_destroy(d)}
}`)
