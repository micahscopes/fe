// Browser test for emit_scalar_map's in-place storage ABI and width four.
async function checkPlacement(code) {
    const adapter = await navigator.gpu.requestAdapter()
    if (!adapter) throw Error('No WebGPU adapter')
    const device = await adapter.requestDevice()
    try {
        const n = 65537, bytes = n * 4
        const input = Uint32Array.from({length:n}, (_, i) => i === n-1 ? 0xffffffff : i)
        const U = GPUBufferUsage
        const cells = device.createBuffer({size:bytes+4, usage:U.STORAGE|U.COPY_SRC|U.COPY_DST})
        const read = device.createBuffer({size:bytes+4, usage:U.MAP_READ|U.COPY_DST})
        device.queue.writeBuffer(cells, 0, input)
        device.queue.writeBuffer(cells, bytes, new Uint32Array([0xdeadbeef]))
        device.pushErrorScope('validation')
        const pipeline = await device.createComputePipelineAsync({
            layout:'auto', compute:{module:device.createShaderModule({code})}
        })
        const group = device.createBindGroup({layout:pipeline.getBindGroupLayout(0),
            entries:[{binding:0, resource:{buffer:cells, size:bytes}}]})
        const enc = device.createCommandEncoder()
        const pass = enc.beginComputePass()
        pass.setPipeline(pipeline)
        pass.setBindGroup(0, group)
        pass.dispatchWorkgroups(Math.ceil(n/4))
        pass.end()
        enc.copyBufferToBuffer(cells, 0, read, 0, bytes+4)
        device.queue.submit([enc.finish()])
        const error = await device.popErrorScope()
        if (error) throw Error(error.message)
        await read.mapAsync(GPUMapMode.READ)
        const result = new Uint32Array(read.getMappedRange())
        for (let i=0; i<n; i++) {
            let expected = 0
            for (let j=0; j<16; j++) expected = 2*expected + ((input[i] >>> j) & 1)
            if (result[i] !== expected) throw Error('Wrong placement at '+i)
        }
        if (result[n] !== 0xdeadbeef) throw Error('Guard overwritten')
        read.unmap()
        return {vendor:adapter.info.vendor, architecture:adapter.info.architecture, checked:n}
    } finally { device.destroy() }
}
