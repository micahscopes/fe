export async function checkRecords(code, input, count, outputWords, verify) {
    const adapter = await navigator.gpu.requestAdapter()
    if (!adapter) throw Error('Missing adapter')
    const d = await adapter.requestDevice()
    try {
        const U = GPUBufferUsage, size = count*outputWords*4
        d.pushErrorScope('validation')
        const src = d.createBuffer({size:input.byteLength,usage:U.COPY_DST|U.STORAGE})
        const dst = d.createBuffer({size,usage:U.STORAGE|U.COPY_SRC})
        const read = d.createBuffer({size,usage:U.COPY_DST|U.MAP_READ})
        d.queue.writeBuffer(src,0,input)
        const pipe = await d.createComputePipelineAsync({
            layout:'auto',compute:{module:d.createShaderModule({code})}
        })
        const group = d.createBindGroup({layout:pipe.getBindGroupLayout(0),
            entries:[src,dst].map((buffer,binding)=>({binding,resource:{buffer}}))})
        const enc = d.createCommandEncoder(), pass = enc.beginComputePass()
        pass.setPipeline(pipe)
        pass.setBindGroup(0,group)
        pass.dispatchWorkgroups(Math.ceil(count/16))
        pass.end()
        enc.copyBufferToBuffer(dst,0,read,0,size)
        d.queue.submit([enc.finish()])
        const err = await d.popErrorScope()
        if (err) throw Error(err.message)
        await read.mapAsync(GPUMapMode.READ)
        const checked = verify(new Uint32Array(read.getMappedRange()))
        read.unmap()
        return {checked,vendor:adapter.info.vendor,architecture:adapter.info.architecture}
    } finally { d.destroy() }
}
