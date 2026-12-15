// DevTools fixture. The Fe plan sets the tile size and number of launches.
async function measureRows(cases, repeats = 12) {
    const adapter = await navigator.gpu.requestAdapter()
    const device = await adapter.requestDevice({requiredFeatures:['timestamp-query']})
    const {vendor, architecture} = adapter.info
    const U = GPUBufferUsage
    const buffer = (size, usage) => device.createBuffer({size, usage})
    const samples = []
    try {
        for (const {name, code, plan, expected} of cases) {
            const [width, group, steps, rows, columns] = plan
            if (!width || rows % width || group !== steps || steps !== 15 || columns !== 36)
                throw Error('fixture requires complete tiles and a single chain pass')
            const lower = name === 'lower'
            const count = rows / width, lanes = width * columns, bytes = lanes * 20
            const module = device.createShaderModule({code})
            const pipeline = await device.createComputePipelineAsync({
                layout:'auto', compute:{module, entryPoint:'main'},
            })
            const bind = (index, buffers) => device.createBindGroup({
                layout:pipeline.getBindGroupLayout(index),
                entries:buffers.map((buffer,binding)=>({binding, resource:{buffer}})),
            })
            const status = buffer(4, U.STORAGE | U.COPY_SRC | U.COPY_DST)
            const faults = bind(1,[status])
            const tiles = Array.from({length:count}, (_, t) => {
                const header = lower ? 36 : 32
                const data = new Uint8Array(header + bytes)
                const words = new Uint32Array(data.buffer)
                words.set([lanes, t*width, 0])
                for (let i=0;i<18;i++) data[12+i]=i
                if (lower) words[8]=0x0abcdef0>>>5
                for (let j=0;j<lanes;j++) {
                    const lane = t*lanes+j
                    for (let i=0;i<18;i++) data[header+20*j+i]=lane*37+(lane>>>8)+i*13
                }
                const input = buffer(data.length,U.STORAGE|U.COPY_DST)
                const output = buffer(bytes,U.STORAGE|U.COPY_SRC|U.COPY_DST)
                return {input,output,data,bindings:bind(0,[input,output])}
            })
            const queries = device.createQuerySet({type:'timestamp',count:2*count})
            const times = buffer(16*count,U.QUERY_RESOLVE|U.COPY_SRC)
            const end = bytes*count
            const read = buffer(end+16*count+4,U.COPY_DST|U.MAP_READ)
            for (let round=0;round<=repeats;round++) {
                const start = performance.now()
                const enc = device.createCommandEncoder()
                enc.clearBuffer(status)
                tiles.forEach(({input,output,data,bindings},i)=>{
                    device.queue.writeBuffer(input,0,data)
                    enc.clearBuffer(output)
                    const pass = enc.beginComputePass({timestampWrites:{
                        querySet:queries, beginningOfPassWriteIndex:2*i, endOfPassWriteIndex:2*i+1,
                    }})
                    pass.setPipeline(pipeline)
                    pass.setBindGroup(0,bindings)
                    pass.setBindGroup(1,faults)
                    pass.dispatchWorkgroups(Math.ceil(lanes/64))
                    pass.end()
                    enc.copyBufferToBuffer(output,0,read,i*bytes,bytes)
                })
                enc.resolveQuerySet(queries,0,2*count,times,0)
                enc.copyBufferToBuffer(times,0,read,end,16*count)
                enc.copyBufferToBuffer(status,0,read,end+16*count,4)
                device.queue.submit([enc.finish()])
                await read.mapAsync(GPUMapMode.READ)
                const result = read.getMappedRange()
                const ms = performance.now()-start
                if (new Uint32Array(result,end+16*count)[0]) throw Error('Fe fault')
                const ticks = new BigUint64Array(result,end,2*count)
                let ns = 0
                for (let i=0;i<count;i++) ns+=Number(ticks[2*i+1]-ticks[2*i])
                const digest = await crypto.subtle.digest('SHA-256',result.slice(0,end))
                if (Array.from(new Uint8Array(digest),b=>b.toString(16).padStart(2,'0')).join('')!==expected)
                    throw Error(name+' output mismatch')
                read.unmap()
                samples.push({name,round,ns,ms})
            }
        }
        return {vendor,architecture,samples}
    } finally {
        device.destroy()
    }
}
