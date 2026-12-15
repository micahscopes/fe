// Diagnostic fixture for the three CTFE representation choices.
// Cross a workgroup boundary and keep the last 63 lanes inactive.
async function checkProducts(shaders) {
    const adapter = await navigator.gpu.requestAdapter()
    const device = await adapter.requestDevice()
    const {vendor, architecture} = adapter.info
    const n = 65 * 16, poison = 0xdeadbeef
    const a = Uint32Array.from({length:n}, (_,i)=>Math.imul(i,2654435761))
    const b = Uint32Array.from({length:n}, (_,i)=>0xffffffff-Math.imul(i,13007))
    const expected = new Uint32Array(n+1)
    expected[n] = poison
    for(let base=0;base<n;base+=16) {
        for(let k=0;k<16;k++) {
            let sum=0n
            for(let i=0;i<16;i++)
                sum+=BigInt(a[base+i])*BigInt(b[base+((k-i+16)%16)])
            expected[base+k]=Number(sum%2013265921n)
        }
    }
    const U=GPUBufferUsage
    const data = words => {
        const buf=device.createBuffer({size:words.byteLength,usage:U.STORAGE|U.COPY_DST|U.COPY_SRC})
        device.queue.writeBuffer(buf,0,words)
        return buf
    }
    const results={}
    try {
        const left=data(a),right=data(b)
        for(const name of ['poly_cc','poly_mc','poly_mm']) {
            const module=device.createShaderModule({code:shaders[name]})
            const pipeline=await device.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint:'main'}})
            const group=(index,bs)=>device.createBindGroup({
                layout:pipeline.getBindGroupLayout(index),
                entries:bs.map((buffer,binding)=>({binding,resource:{buffer}}))
            })
            const dst=data(new Uint32Array(n+1).fill(poison)),status=data(new Uint32Array(1))
            const read=device.createBuffer({size:4*(n+2),usage:U.COPY_DST|U.MAP_READ})
            const enc=device.createCommandEncoder()
            const pass=enc.beginComputePass()
            pass.setPipeline(pipeline)
            pass.setBindGroup(0,group(0,[left,dst,right]))
            pass.setBindGroup(1,group(1,[status]))
            pass.dispatchWorkgroups(2)
            pass.end()
            enc.copyBufferToBuffer(dst,0,read,0,4*(n+1))
            enc.copyBufferToBuffer(status,0,read,4*(n+1),4)
            device.queue.submit([enc.finish()])
            await read.mapAsync(GPUMapMode.READ)
            const got=new Uint32Array(read.getMappedRange())
            if(got[n+1]) throw Error(name+' fault '+got[n+1])
            for(let i=0;i<=n;i++) if(got[i]!==expected[i])
                throw Error(name+' word '+i+' got '+got[i]+' expected '+expected[i])
            results[name]={products:n/16,coefficients:n,guard:got[n],status:got[n+1]}
            read.unmap()
        }
        return {vendor,architecture,results}
    } finally { device.destroy() }
}
