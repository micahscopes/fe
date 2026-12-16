// Hardware replay. Validate every cut against Fe's graph and Wasm pair,
// then check the complete transform with the independent BigInt oracle.
async function checkPass(fixture) {
    const {key,plan,bench,specialize}=fixture
    const {n,bytes,params,vectors}=await passFixture(fixture,reference,variedInputs)
    const adapter=await host.GPU_requestAdapter(host.Navigator_get_gpu(navigator))
    const device=bench?await host.GPUAdapter_requestDevice(adapter,
        host.GPUDeviceDescriptor_make_requiredFeatures(['timestamp-query'])):
        await host.GPUAdapter_requestDevice(adapter)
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
        return {pipe,dst,rows,width:pass.width}
    }
    // Each published row lives in a distinct range until host readback.
    // Only the last row of a region feeds its successor.
    const connect=async mode=>{
        const stages=await Promise.all(plan.map(x=>stage(x,mode)))
        let input=src,offset=0
        for(const [i,s] of stages.entries()) {
            const {start,width,parameters}=plan[i]
            const entries=[
                host.GPUBindGroupEntry_make_binding_resource(0,host.GPUBufferBinding_make_buffer_offset_size(input,offset,bytes)),
                host.GPUBindGroupEntry_make_binding_resource(1,host.GPUBufferBinding_make_buffer(s.dst))
            ]
            if(parameters) {
                const factors=buffer(width*bytes,U.STORAGE|U.COPY_DST)
                host.GPUQueue_writeBuffer(q,factors,0,params.subarray(start*n,(start+width)*n))
                entries.push(host.GPUBindGroupEntry_make_binding_resource(2,host.GPUBufferBinding_make_buffer(factors)))
            }
            s.group=host.GPUDevice_createBindGroup(device,host.GPUBindGroupDescriptor_make_layout_entries(
                host.GPUComputePipeline_getBindGroupLayout(s.pipe,0),entries))
            input=s.dst
            offset=(s.rows-1)*bytes
        }
        return stages
    }
    const record=(enc,stages,count,extra,descriptor)=>{
        const pass=host.GPUCommandEncoder_beginComputePass(enc,descriptor)
        for(let i=0;i<count;i++) for(const {pipe,group,width} of stages){
            host.GPUComputePassEncoder_setPipeline(pass,pipe)
            host.GPUComputePassEncoder_setBindGroup(pass,0,group)
            host.GPUComputePassEncoder_dispatchWorkgroups(pass,(n>>width)+extra)
        }
        host.GPUComputePassEncoder_end(pass)
    }
    const report={key,specialize,vendor:adapter.info.vendor,architecture:adapter.info.architecture,
        widths:plan.map(x=>x.width),trace:0,scheduled:0,published:plan.flatMap(x=>x.cuts.map(i=>x.start+i+1)),vectors:0}
    try {
        host.GPUDevice_pushErrorScope(device,'validation')
        const modes={}
        for(const mode of ['trace','scheduled']) modes[mode]=await connect(mode)
        const error=await host.GPUDevice_popErrorScope(device)
        if(error) throw Error(error.message)
        const cases=[...vectors()]
        for(const {input,cuts} of cases) {
            for(const [mode,passes] of Object.entries(modes)) {
                host.GPUDevice_pushErrorScope(device,'validation')
                host.GPUQueue_writeBuffer(q,src,0,input)
                const enc=host.GPUDevice_createCommandEncoder(device)
                for(const {dst,rows} of passes)
                    host.GPUQueue_writeBuffer(q,dst,0,new Uint32Array(n*rows).fill(0xffffffff))
                // One extra workgroup exercises the uniform bounds guard.
                record(enc,passes,1,1)
                let offset=0
                for(const {dst,rows} of passes) {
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
        if(bench) {
            host.GPUDevice_pushErrorScope(device,'validation')
            const query=host.GPUDevice_createQuerySet(device,host.GPUQuerySetDescriptor_make_type_count('timestamp',2))
            const descriptor=host.GPUComputePassDescriptor_make_timestampWrites(
                host.GPUComputePassTimestampWrites_make_querySet_beginningOfPassWriteIndex_endOfPassWriteIndex(query,0,1))
            const resolve=buffer(256,U.QUERY_RESOLVE|U.COPY_SRC)
            const {dst,rows}=modes.scheduled.at(-1)
            report.samples=[]
            const counts=[1,8,32]
            for(let round=0;round<15;round++) for(let j=0;j<counts.length;j++){
                const count=counts[(round+j)%counts.length]
                const {input,cuts}=cases[round%3]
                const start=performance.now()
                host.GPUQueue_writeBuffer(q,src,0,input)
                const enc=host.GPUDevice_createCommandEncoder(device)
                record(enc,modes.scheduled,count,0,descriptor)
                host.GPUCommandEncoder_resolveQuerySet(enc,query,0,2,resolve,0)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,resolve,0,read,0,16)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,(rows-1)*bytes,read,256,bytes)
                host.GPUQueue_submit(q,[host.GPUCommandEncoder_finish(enc)])
                await host.GPUBuffer_mapAsync(read,GPUMapMode.READ,0,256+bytes)
                const elapsed=performance.now()-start
                const mapped=host.GPUBuffer_getMappedRange(read,0,256+bytes)
                const [begin,end]=new BigUint64Array(mapped,0,2)
                const result=new Uint32Array(mapped,256,n)
                for(let i=0;i<n;i++) if(result[i]!==cuts[15*n+i]) throw Error('timed spectrum mismatch '+i)
                host.GPUBuffer_unmap(read)
                if(end<begin) throw Error('invalid timestamps')
                if(round>=3) report.samples.push([round-3,count,Number(end-begin),Math.round(elapsed*1e6)])
            }
            const error=await host.GPUDevice_popErrorScope(device)
            if(error) throw Error(error.message)
        }
        return report
    } finally { host.GPUDevice_destroy(device) }
}
