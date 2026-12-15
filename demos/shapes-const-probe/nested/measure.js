// DevTools measurement fixture only. Supply emitted WGSL by entry name.
// Every sample uploads inputs and reads all outputs, status, guard and timestamps.
async function measure(shaders, counts = [1, 64, 1024, 4096], repeats = 11, planner = null) {
    const inverse = Object.keys(shaders).every(name => name.startsWith('inverse_'))
    let choose
    if (planner) {
        if (!inverse || !shaders.inverse_direct || !shaders.inverse_roomy)
            throw Error('Missing inversion candidates')
        const {instance:{exports:fe}}=await WebAssembly.instantiate(
            Uint8Array.from(atob(planner), c=>c.charCodeAt(0)),
            {env:{__fe_revert(){throw Error('Fe trap')},sys_wasm_log_u64(){throw Error('unexpected log')}}})
        choose=fe.choose_inverse
        if (choose(0) || choose(4097) || choose(-1)) throw Error('unpriced launch')
    }
    const adapter = await navigator.gpu.requestAdapter()
    const device = await adapter.requestDevice({requiredFeatures: ['timestamp-query']})
    const {vendor, architecture} = adapter.info
    const log = {vendor, architecture, compileMs: {}, samples: []}
    const U = GPUBufferUsage
    const buffer = (size, usage) => device.createBuffer({size, usage})
    const pipelines = {}
    try {
        for (const [name, code] of Object.entries(shaders)) {
            const t = performance.now()
            const module = device.createShaderModule({code})
            pipelines[name] = await device.createComputePipelineAsync({
                layout: 'auto', compute: {module, entryPoint: 'main'},
            })
            log.compileMs[name] = performance.now() - t
        }
        const p = 2013265921n
        function power(a, n) {
            let v = 1n
            for (; n; n >>= 1n, a = a*a%p) if (n & 1n) v = v*a%p
            return v
        }
        const root = power(31n, (p-1n)/16n)
        if (power(root, 8n) !== p-1n) throw Error('wrong root')
        const factors = Array.from({length: 256}, (_, i) =>
            power(root, BigInt((i>>4)*(i%16))))
        const queries = device.createQuerySet({type: 'timestamp', count: 2})
        const times = buffer(16, U.QUERY_RESOLVE | U.COPY_SRC)
        for (const count of counts) {
            const words = 16*count, bytes = 4*words
            const xs = Uint32Array.from({length: words}, (_, i) =>
                (Math.imul(i+1, 2654435761) ^ (i>>3)) >>> 0)
            if (inverse) {
                xs[0] = 0
                xs[1] = Number(p)
                xs[2] = 0xffffffff
                for (let i = 31; i < words; i += 47) xs[i] = 0
            }
            const want = Uint32Array.from(xs, (x, i) => {
                if (inverse) return Number(power(BigInt(x), p-2n))
                let sum = 0n
                for (let j=0; j<16; j++) sum += BigInt(xs[(i & ~15)+j])*factors[(i%16)*16+j]
                return Number(sum%p)
            })
            const input = buffer(bytes, U.STORAGE | U.COPY_DST)
            const output = buffer(bytes+4, U.STORAGE | U.COPY_SRC | U.COPY_DST)
            const status = buffer(4, U.STORAGE | U.COPY_SRC | U.COPY_DST)
            const read = buffer(bytes+24, U.MAP_READ | U.COPY_DST)
            const sentinel = new Uint32Array(words+1).fill(0xdeadbeef)
            const names = Object.keys(pipelines)
            const selected = choose ? choose(count)>>>0 : 0
            if (choose && !selected) throw Error('No calibrated plan')
            const selectedName = selected&1 ? 'inverse_roomy' : 'inverse_direct'
            if (choose) {
                const lanes = selected&1 ? count : words
                if ((selected>>>1)!==Math.ceil(lanes/64)) throw Error('wrong dispatch extent')
                names.push('inverse_selected')
            }
            const bind = (pipeline, index, buffers) => device.createBindGroup({
                layout: pipeline.getBindGroupLayout(index),
                entries: buffers.map((buffer,binding) => ({binding, resource: {buffer}})),
            })
            const groups = names.map(n => {
                const pipe = pipelines[n === 'inverse_selected' ? selectedName : n]
                return [bind(pipe,0,[input,output]),bind(pipe,1,[status])]
            })
            for (let round = 0; round <= repeats; round++) {
                for (let j=0; j<names.length; j++) {
                    const i = (round+j)%names.length, name = names[i]
                    const planned = name === 'inverse_selected'
                    const kernel = planned ? selectedName : name
                    const t = performance.now()
                    device.queue.writeBuffer(input, 0, xs)
                    device.queue.writeBuffer(output, 0, sentinel)
                    const enc = device.createCommandEncoder()
                    enc.clearBuffer(status)
                    const pass = enc.beginComputePass({timestampWrites: {
                        querySet: queries, beginningOfPassWriteIndex: 0, endOfPassWriteIndex: 1,
                    }})
                    pass.setPipeline(pipelines[kernel])
                    pass.setBindGroup(0,groups[i][0])
                    pass.setBindGroup(1,groups[i][1])
                    pass.dispatchWorkgroups(planned ? selected>>>1 : Math.ceil((name === 'inverse_direct' ? words : count)/64))
                    pass.end()
                    enc.resolveQuerySet(queries,0,2,times,0)
                    enc.copyBufferToBuffer(times,0,read,0,16)
                    enc.copyBufferToBuffer(output,0,read,16,bytes+4)
                    enc.copyBufferToBuffer(status,0,read,bytes+20,4)
                    device.queue.submit([enc.finish()])
                    await read.mapAsync(GPUMapMode.READ)
                    const data = read.getMappedRange()
                    const ms = performance.now()-t
                    const [begin,end] = new BigUint64Array(data,0,2)
                    const got = new Uint32Array(data,16)
                    if (got[words+1] || got[words] !== sentinel[words]) throw Error(name+' fault or guard')
                    for (let k=0;k<words;k++) if (got[k] !== want[k]) throw Error(name+' mismatch '+k)
                    log.samples.push({name,kernel,count,round,ns:Number(end-begin),ms})
                    read.unmap()
                }
            }
            for (const b of [read,status,input,output]) b.destroy()
        }
        return log
    } finally {
        device.destroy()
    }
}
