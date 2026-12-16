// DevTools correctness test. Load check.js for the independent reference.
async function checkTile(shader, oracle=reference) {
    const adapter = await navigator.gpu.requestAdapter()
    if (!adapter || adapter.info.isFallbackAdapter) throw Error('hardware adapter required')
    const {vendor,architecture} = adapter.info
    const device = await adapter.requestDevice()
    const U = GPUBufferUsage, guard = 0xdeadbeef
    const data = words => {
        const buffer = device.createBuffer({size:words.byteLength,usage:U.STORAGE|U.COPY_DST|U.COPY_SRC})
        device.queue.writeBuffer(buffer,0,words)
        return buffer
    }
    try {
        const module=device.createShaderModule({code:shader})
        const pipeline=await device.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint:'main'}})
        const group=(index,buffers)=>device.createBindGroup({
            layout:pipeline.getBindGroupLayout(index),
            entries:buffers.map((buffer,binding)=>({binding,resource:{buffer}}))
        })
        const n=128, count=n+3
        const input = new Uint32Array(n*count)
        const expected = new Uint32Array(input.length+1)
        expected[input.length]=guard
        for(let j=0;j<n;j++) {
            input[j*n+j]=1
            expected.set(oracle(input.subarray(j*n,(j+1)*n)),j*n)
        }
        for(let j=n;j<count;j++) {
            const block=input.subarray(j*n,(j+1)*n)
            for(let i=0;i<n;i++) block[i]=j===n?0xffffffff:j===n+1?Math.imul(i+1,2654435761):i+1
            expected.set(oracle(block),j*n)
        }
        async function run(xs,groups,words,code) {
            const src=data(xs), dst=data(new Uint32Array(words).fill(guard)), status=data(new Uint32Array(1))
            const read=device.createBuffer({size:4*(words+1),usage:U.COPY_DST|U.MAP_READ})
            const enc=device.createCommandEncoder(), pass=enc.beginComputePass()
            pass.setPipeline(pipeline)
            pass.setBindGroup(0,group(0,[src,dst]))
            pass.setBindGroup(1,group(1,[status]))
            pass.dispatchWorkgroups(groups)
            pass.end()
            enc.copyBufferToBuffer(dst,0,read,0,4*words)
            enc.copyBufferToBuffer(status,0,read,4*words,4)
            device.queue.submit([enc.finish()])
            await read.mapAsync(GPUMapMode.READ)
            const actual=new Uint32Array(read.getMappedRange())
            if(actual[words]!==code) throw Error('status '+actual[words]+' expected '+code)
            for(let i=0;i<words;i++)
                if(actual[i] !== (code ? guard : expected[i])) throw Error('word '+i+' got '+actual[i])
            read.unmap()
        }
        await run(input,count,input.length+1,0)
        await run(input.subarray(0,255),2,257,0x32)
        await run(input.subarray(0,256),2,255,0x32)
        return {vendor,architecture,groups:count,words:input.length,shortBindingsRejected:2}
    } finally {device.destroy()}
}
