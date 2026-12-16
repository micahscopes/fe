// Hardware replay. Validate every cut against Fe's graph and Wasm pair,
// then check the complete transform with the independent BigInt oracle.
async function checkPass(fixture) {
    const {key,plan}=fixture
    const {n,bytes,params,vectors}=await passFixture(fixture,reference,variedInputs)
    const adapter=await host.GPU_requestAdapter(host.Navigator_get_gpu(navigator))
    const device=await host.GPUAdapter_requestDevice(adapter)
    const q=host.GPUDevice_get_queue(device), U=GPUBufferUsage
    const buffer=(size,usage)=>host.GPUDevice_createBuffer(device,
        host.GPUBufferDescriptor_make_size_usage(size,usage))
    const src=buffer(bytes,U.COPY_DST|U.STORAGE)
    const read=buffer(16*bytes,U.MAP_READ|U.COPY_DST)
    const stage=async (pass,mode)=>{
        const module=host.GPUDevice_createShaderModule(device,
            host.GPUShaderModuleDescriptor_make_code(pass[mode]))
        const desc=host.GPUProgrammableStage_make_module_entryPoint(module,undefined)
        const pipe=await host.GPUDevice_createComputePipelineAsync(device,
            host.GPUComputePipelineDescriptor_make_layout_compute('auto',desc))
        const rows=mode==='trace'?pass.width:pass.cuts.length
        const dst=buffer(rows*bytes,U.STORAGE|U.COPY_SRC|U.COPY_DST)
        const factors=buffer(pass.width*bytes,U.STORAGE|U.COPY_DST)
        host.GPUQueue_writeBuffer(q,factors,0,params.subarray(pass.start*n,(pass.start+pass.width)*n))
        const entries=[src,dst,factors].map((b,i)=>host.GPUBindGroupEntry_make_binding_resource(i,
            host.GPUBufferBinding_make_buffer(b)))
        const group=host.GPUDevice_createBindGroup(device,host.GPUBindGroupDescriptor_make_layout_entries(
            host.GPUComputePipeline_getBindGroupLayout(pipe,0),entries))
        return {pipe,group,dst,rows,width:pass.width}
    }
    const report={key,vendor:adapter.info.vendor,architecture:adapter.info.architecture,
        widths:plan.map(x=>x.width),trace:0,scheduled:0,published:plan.flatMap(x=>x.cuts.map(i=>x.start+i+1)),vectors:0}
    try {
        host.GPUDevice_pushErrorScope(device,'validation')
        const modes={}
        for(const mode of ['trace','scheduled']) modes[mode]=await Promise.all(plan.map(x=>stage(x,mode)))
        const error=await host.GPUDevice_popErrorScope(device)
        if(error) throw Error(error.message)
        for(const {input,cuts} of vectors()) {
            for(const [mode,passes] of Object.entries(modes)) {
                host.GPUDevice_pushErrorScope(device,'validation')
                host.GPUQueue_writeBuffer(q,src,0,input)
                const enc=host.GPUDevice_createCommandEncoder(device)
                let offset=0
                for(const {pipe,group,dst,rows,width} of passes) {
                    host.GPUQueue_writeBuffer(q,dst,0,new Uint32Array(n*rows).fill(0xffffffff))
                    const pass=host.GPUCommandEncoder_beginComputePass(enc)
                    host.GPUComputePassEncoder_setPipeline(pass,pipe)
                    host.GPUComputePassEncoder_setBindGroup(pass,0,group)
                    // Deliberately launch one extra workgroup to test the uniform guard.
                    host.GPUComputePassEncoder_dispatchWorkgroups(pass,(n>>width)+1)
                    host.GPUComputePassEncoder_end(pass)
                    host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,(rows-1)*bytes,src,0,bytes)
                    host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,0,read,offset,rows*bytes)
                    offset+=rows*bytes
                }
                host.GPUQueue_submit(q,[host.GPUCommandEncoder_finish(enc)])
                const error=await host.GPUDevice_popErrorScope(device)
                if(error) throw Error(error.message)
                await host.GPUBuffer_mapAsync(read,GPUMapMode.READ)
                const values=new Uint32Array(host.GPUBuffer_getMappedRange(read)).slice()
                host.GPUBuffer_unmap(read)
                let at=0
                for(const {start,width,cuts:published} of plan) {
                    for(let d=start;d<start+width;d++) {
                        if(mode!=='trace'&&!published.includes(d-start)) continue
                        for(let i=0;i<n;i++,at++) if(values[at]!==cuts[d*n+i])
                            throw Error([key,mode,report.vectors,d,i,values[at],cuts[d*n+i]].join(' '))
                    }
                }
                report[mode]+=at
            }
            report.vectors++
        }
        return report
    } finally { host.GPUDevice_destroy(device) }
}
