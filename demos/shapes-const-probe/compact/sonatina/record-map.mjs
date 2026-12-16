// Load ../gpu-host.js as a classic script before running this diagnostic.
// Output and optional status each expose one extra record. An invocation
// just beyond the input count must write neither, even on a partial group.
export async function checkRecords(code,input,count,outputWords,verify,codes=null,params=null) {
    if (codes && codes.length!==count) throw Error('Wrong status count')
    const adapter = await host.GPU_requestAdapter(host.Navigator_get_gpu(navigator))
    if (!adapter) throw Error('Missing adapter')
    const d = await host.GPUAdapter_requestDevice(adapter)
    try {
        const U = GPUBufferUsage, queue = host.GPUDevice_get_queue(d)
        const outputSize = (count+1)*outputWords*4
        const statusSize = codes ? (count+1)*4 : 0
        const buffer = (size,usage)=>host.GPUDevice_createBuffer(d,
            host.GPUBufferDescriptor_make_size_usage(size,usage))
        host.GPUDevice_pushErrorScope(d,'validation')
        const src = buffer(input.byteLength,U.COPY_DST|U.STORAGE)
        const dst = buffer(outputSize,U.STORAGE|U.COPY_SRC|U.COPY_DST)
        const read = buffer(outputSize+statusSize,U.COPY_DST|U.MAP_READ)
        const bindings = [src,dst]
        const sentinel = Uint32Array.from({length:outputSize/4},(_,i)=>0xdeadbeef^i)
        host.GPUQueue_writeBuffer(queue,src,0,input)
        host.GPUQueue_writeBuffer(queue,dst,0,sentinel)
        if (codes) {
            const status = buffer(statusSize,U.STORAGE|U.COPY_SRC|U.COPY_DST)
            bindings.push(status)
            host.GPUQueue_writeBuffer(queue,status,0,new Uint32Array(count+1).fill(0xffffffff))
        }
        if(params){
            if(!codes||!(params instanceof Uint32Array)||!params.length)throw Error('Invalid shared words')
            const shared=buffer(params.byteLength,U.STORAGE|U.COPY_DST)
            host.GPUQueue_writeBuffer(queue,shared,0,params)
            bindings.push(shared)
        }
        const module = host.GPUDevice_createShaderModule(d,host.GPUShaderModuleDescriptor_make_code(code))
        const stage = host.GPUProgrammableStage_make_module_entryPoint(module,undefined)
        const pipe = await host.GPUDevice_createComputePipelineAsync(d,
            host.GPUComputePipelineDescriptor_make_layout_compute('auto',stage))
        const entries = bindings.map((b,i)=>host.GPUBindGroupEntry_make_binding_resource(i,
            host.GPUBufferBinding_make_buffer(b)))
        const group = host.GPUDevice_createBindGroup(d,host.GPUBindGroupDescriptor_make_layout_entries(
            host.GPUComputePipeline_getBindGroupLayout(pipe,0),entries))
        const enc = host.GPUDevice_createCommandEncoder(d)
        const pass = host.GPUCommandEncoder_beginComputePass(enc)
        host.GPUComputePassEncoder_setPipeline(pass,pipe)
        host.GPUComputePassEncoder_setBindGroup(pass,0,group)
        host.GPUComputePassEncoder_dispatchWorkgroups(pass,Math.ceil(count/16))
        host.GPUComputePassEncoder_end(pass)
        host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,0,read,0,outputSize)
        if (codes) host.GPUCommandEncoder_copyBufferToBuffer(enc,bindings[2],0,read,outputSize,statusSize)
        host.GPUQueue_submit(queue,[host.GPUCommandEncoder_finish(enc)])
        const error = await host.GPUDevice_popErrorScope(d)
        if (error) throw Error(error.message)
        await host.GPUBuffer_mapAsync(read,GPUMapMode.READ)
        const data = new Uint32Array(host.GPUBuffer_getMappedRange(read)).slice()
        host.GPUBuffer_unmap(read)
        if (codes) {
            for (let i=0;i<=count;i++) {
                const expected = i===count ? 0xffffffff : codes[i]
                const actual = data[outputSize/4+i]
                if (actual!==expected) throw Error('Status '+i+' expected '+expected+' got '+actual)
            }
        }
        for (let i=0;i<=count;i++) {
            if (i!==count && !codes?.[i]) continue
            for (let j=0;j<outputWords;j++) {
                const at = i*outputWords+j
                if (data[at]!==sentinel[at]) throw Error('Unexpected output write at '+at)
            }
        }
        const checked = verify(data.subarray(0,count*outputWords))
        return {checked,faults:codes?.filter(Boolean).length??0,
            vendor:adapter.info.vendor,architecture:adapter.info.architecture}
    } finally { host.GPUDevice_destroy(d) }
}
