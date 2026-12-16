// Browser oracle for the generated 16-point entries. No framework required.
async function checkCuts(shaders) {
    const adapter = await navigator.gpu.requestAdapter()
    if (!adapter || adapter.info.isFallbackAdapter) throw Error('hardware WebGPU required')
    const {vendor, architecture} = adapter.info
    const device = await adapter.requestDevice()
    const U = GPUBufferUsage, poison = 0xdeadbeef, p = 2013265921n
    const data = count => device.createBuffer({
        size:4*count, usage:U.STORAGE|U.COPY_SRC|U.COPY_DST
    })
    // Each complete subtree transforms a strided subsequence. Compute it
    // by the definition, without using the butterfly or layer descriptors.
    function reference(input, end, name) {
        const size = 1 << end, stride = 16/size
        let root = 1n
        for (let a=31n, e=(p-1n)/BigInt(size); e; e>>=1n, a=a*a%p)
            if (e&1n) root = root*a%p
        return Uint32Array.from({length:16}, (_,slot) => {
            const row = Math.floor(slot/size), freq = slot%size
            let sum = 0n
            for (let j=0; j<size; j++)
                sum += BigInt(input[row+j*stride]) * (root**BigInt((freq*j)%size))
            // The third layer is inside the second half of the bush.
            // Its lower two frequency bits have already acquired the
            // outer phase for the remaining input digit.
            if (end===3 || (end===2 && (name==='right16' || name==='hybrid16'))) {
                let w=1n
                for(let a=31n,e=(p-1n)/16n;e;e>>=1n,a=a*a%p)
                    if(e&1n) w=w*a%p
                sum *= w**BigInt(row*(freq%(size/2)))
            }
            return Number(sum%p)
        })
    }
    const cases = Array.from({length:16}, (_,i) => {
        const v = new Uint32Array(16)
        v[i] = 1
        return v
    })
    cases.push(Uint32Array.from({length:16}, (_,i)=>Math.imul(i+1,2654435761)))
    let rejected = 0
    const traces = {}, errors = []
    device.addEventListener('uncapturederror', e=>errors.push(e.error.message))
    try {
        const src=data(16), dst=data(34), cmd=data(1), status=data(1)
        const read=device.createBuffer({size:140,usage:U.COPY_DST|U.MAP_READ})
        for (const name of ['split16','private16','publish16','observed16','middle16','left16','right16','hybrid16','guarded16']) {
            const module=device.createShaderModule({code:shaders[name]})
            const pipe=await device.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint:'main'}})
            const group=(index,buffers)=>device.createBindGroup({
                layout:pipe.getBindGroupLayout(index),
                entries:buffers.map((buffer,binding)=>({binding,resource:{buffer}}))
            })
            const bindings=[group(0,[src,dst,cmd]),group(1,[status])]
            const split = name==='split16'||name==='observed16'
            const expectedTrace=name==='middle16'?[0,1,3,4]:split?[0,1,2,4]:[0,2,4]
            async function launch(start,values) {
                device.queue.writeBuffer(src,0,values)
                device.queue.writeBuffer(dst,0,new Uint32Array(34).fill(poison))
                device.queue.writeBuffer(cmd,0,new Uint32Array([start]))
                device.queue.writeBuffer(status,0,new Uint32Array(1))
                const enc=device.createCommandEncoder(), pass=enc.beginComputePass()
                pass.setPipeline(pipe)
                bindings.forEach((g,i)=>pass.setBindGroup(i,g))
                pass.dispatchWorkgroups(1)
                pass.end()
                enc.copyBufferToBuffer(dst,0,read,0,136)
                enc.copyBufferToBuffer(status,0,read,136,4)
                device.queue.submit([enc.finish()])
                await read.mapAsync(GPUMapMode.READ)
                const words=new Uint32Array(read.getMappedRange()).slice()
                read.unmap()
                return words
            }
            for (const start of [1,2,3,4,0xffffffff]) {
                if (start<4 && expectedTrace.includes(start)) continue
                const words=await launch(start,cases[0])
                if (words[34]!==1 || words.subarray(0,34).some(x=>x!==poison))
                    throw Error(JSON.stringify({name,start,status:words[34],unexpectedStore:true}))
                rejected++
            }
            for (const [vector,input] of cases.entries()) {
                const trace = [0]
                let values = input
                while (trace.at(-1)<4) {
                    const start=trace.at(-1)
                    const words=await launch(start,values)
                    const end=words[32]
                    if (words[34] || words[33]!==poison || end!==expectedTrace[trace.length])
                        throw Error(JSON.stringify({name,vector,start,end,status:words[34],guard:words[33]}))
                    const want=reference(input,end,name)
                    const copy=name==='publish16'&&start===0 ? reference(input,1)
                        :name==='middle16'&&start===1 ? reference(input,2) : null
                    for (let i=0;i<16;i++) {
                        if (words[i]!==want[i] || words[i+16]!== (copy?copy[i]:poison))
                            throw Error(JSON.stringify({name,vector,start,end,i,actual:words[i],expected:want[i],copy:words[i+16]}))
                    }
                    trace.push(end)
                    values=words.slice(0,16)
                }
                traces[name]=trace
            }
        }
        if (errors.length) throw Error(errors.join('\n'))
        return {vendor,architecture,vectorsPerEntry:cases.length,traces,rejected}
    } finally { device.destroy() }
}
