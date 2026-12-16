// Diagnostic pass only. Generate the texels from the exact Fe Wasm
// palette. Compare an exact distance index and a truncated escape index.
async function textureProbe(fe){
    const device=await (await navigator.gpu.requestAdapter()).requestDevice({requiredFeatures:['timestamp-query']})
    const U=GPUBufferUsage
    const buffer=(size,usage)=>device.createBuffer({size,usage})
    const map=Uint32Array.from({length:8192},(_,i)=>fe.explorer_display(fe.explorer_lab(0x40000000+i)))
    for(let i=0;i<65536;i++){
        if(map[i&8191]!==fe.explorer_display(fe.explorer_lab(0x40000000+i))>>>0)throw Error('Palette differs')
    }
    const texture=device.createTexture({size:[128,64],format:'r32uint',usage:GPUTextureUsage.TEXTURE_BINDING|GPUTextureUsage.COPY_DST})
    device.queue.writeTexture({texture},map,{bytesPerRow:512},[128,64])
    const module=device.createShaderModule({code:`
        @group(0) @binding(0) var palette: texture_2d<u32>;
        @group(0) @binding(1) var<storage,read> samples: array<u32>;
        @group(0) @binding(2) var<storage,read_write> rgba: array<u32>;
        @compute @workgroup_size(64)
        fn main(@builtin(global_invocation_id) id: vec3u) {
            let x=samples[id.x];
            let i=select(x>>11,x,(x&0x40000000u)!=0u)&8191u;
            let c=textureLoad(palette,vec2u(i&127u,i>>7),0).r;
            rgba[id.x]=select(c,${fe.explorer_display(fe.explorer_lab(0))>>>0}u,x==0u);
        }`})
    const pipeline=await device.createComputePipelineAsync({layout:'auto',compute:{module}})
    const size=128*128*4
    const src=buffer(size,U.STORAGE|U.COPY_DST),dst=buffer(size,U.STORAGE|U.COPY_SRC)
    const read=buffer(size+16,U.MAP_READ|U.COPY_DST),resolve=buffer(16,U.QUERY_RESOLVE|U.COPY_SRC)
    const querySet=device.createQuerySet({type:'timestamp',count:2})
    const group=device.createBindGroup({layout:pipeline.getBindGroupLayout(0),entries:
        [texture.createView(),{buffer:src},{buffer:dst}].map((resource,binding)=>({resource,binding}))})
    return {close:()=>device.destroy(),async run(samples,expected){
        if(samples.byteLength!==size)throw Error('Wrong probe size')
        const start=performance.now()
        device.queue.writeBuffer(src,0,samples)
        const enc=device.createCommandEncoder()
        const pass=enc.beginComputePass({timestampWrites:{querySet,beginningOfPassWriteIndex:0,endOfPassWriteIndex:1}})
        pass.setPipeline(pipeline)
        pass.setBindGroup(0,group)
        pass.dispatchWorkgroups(256)
        pass.end()
        enc.resolveQuerySet(querySet,0,2,resolve,0)
        enc.copyBufferToBuffer(dst,0,read,0,size)
        enc.copyBufferToBuffer(resolve,0,read,size,16)
        device.queue.submit([enc.finish()])
        await read.mapAsync(GPUMapMode.READ)
        const range=read.getMappedRange()
        const [a,b]=new BigUint64Array(range,size,2)
        const pixels=new Uint32Array(range,0,samples.length).slice()
        read.unmap()
        const wall=performance.now()-start
        let changed=0,max=0
        for(let i=0;i<pixels.length;i++)if(pixels[i]!==expected[i]){
            if(samples[i]&0x40000000)throw Error('Distance mismatch')
            changed++
            for(const k of [0,8,16])max=Math.max(max,Math.abs((pixels[i]>>>k&255)-(expected[i]>>>k&255)))
        }
        return {wall,gpu:Number(b-a)/1e6,changed,max}
    }}
}
