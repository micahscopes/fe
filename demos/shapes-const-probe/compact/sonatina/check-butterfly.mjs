// Both backends receive Montgomery residues, including noncanonical words.
const p = 2013265921n, R = 1n << 32n, inverse = 943718400n
if (R * inverse % p !== 1n) throw Error('Invalid scale')
const edges = [0, 1, Number(R%p), Number(p-1n), Number(p), Number(2n*p), 0xffffffff]
const cases = []
for (const x of edges) for (const y of edges) for (const w of edges) cases.push(x,y,w)
let state = 17
while (cases.length < 3*65537) {
    state = (Math.imul(state,1664525)+1013904223) >>> 0
    cases.push(state)
}
const input = new Uint32Array(cases)
const count = input.length/3
function verify(result) {
    if (result.length !== count*2) throw Error('Unexpected output length')
    for (let i=0;i<count;i++) {
        const a = BigInt(input[3*i]) % p
        const b = BigInt(input[3*i+1]) * BigInt(input[3*i+2]) * inverse % p
        if (result[2*i] !== Number((a+b)%p) || result[2*i+1] !== Number((a+p-b)%p))
            throw Error('Incorrect butterfly at '+i)
    }
    return count
}

export async function checkWasm(bytes) {
    const {instance} = await WebAssembly.instantiate(bytes, {env:{__fe_revert(){throw Error('Fe fault')}}})
    const {component} = instance.exports
    const result = new Uint32Array(count*2)
    for (let i=0;i<count;i++) {
        for (let k=0;k<2;k++)
            result[2*i+k] = component(input[3*i],input[3*i+1],input[3*i+2],k)
    }
    return verify(result)
}

export async function checkGpu(code) {
    const adapter = await navigator.gpu.requestAdapter()
    if (!adapter) throw Error('Missing adapter')
    const d = await adapter.requestDevice()
    try {
        const U = GPUBufferUsage, size = count*8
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
