// The generated catalog supplies WebGPU transport. Timestamp queries
// are diagnostic and use the browser's query API directly.
async function measureCheckpoints({sources,hashes,paths,expected,lanes}) {
    const adapter=await host.GPU_requestAdapter(host.Navigator_get_gpu(navigator))
    if(!adapter||adapter.info.isFallbackAdapter)throw Error('Hardware GPU required')
    const {vendor,architecture}=adapter.info
    const d=await host.GPUAdapter_requestDevice(adapter,{requiredFeatures:['timestamp-query']})
    const queue=host.GPUDevice_get_queue(d),U=GPUBufferUsage
    const buffer=(size,usage)=>host.GPUDevice_createBuffer(d,{size,usage})
    const bytes=lanes*20
    const samples=[],refusals=[]
    try{
        const status=buffer(4,U.STORAGE|U.COPY_SRC|U.COPY_DST)
        const querySet=d.createQuerySet({type:'timestamp',count:6})
        const times=buffer(48,U.QUERY_RESOLVE|U.COPY_SRC)
        const reader=buffer(3*bytes+52,U.MAP_READ|U.COPY_DST)
        const jobs=[]
        for(const [mode,code] of sources.entries()){
            const module=host.GPUDevice_createShaderModule(d,{code})
            const pipeline=await host.GPUDevice_createComputePipelineAsync(d,{
                layout:'auto',compute:{module,entryPoint:'main'}})
            const bind=(i,buffers)=>host.GPUDevice_createBindGroup(d,{
                layout:host.GPUComputePipeline_getBindGroupLayout(pipeline,i),
                entries:buffers.map((buffer,binding)=>({binding,resource:{buffer}}))})
            const flags=bind(1,[status])
            const header=mode?40:36
            const data=new Uint8Array(header+bytes)
            const meta=new Uint32Array(data.buffer,0,header/4)
            meta[0]=lanes
            meta[8]=0x0abcdef0>>>5
            for(let i=0;i<18;i++)data[12+i]=i
            for(let j=0;j<lanes;j++)for(let i=0;i<18;i++)
                data[header+20*j+i]=j*37+(j>>>8)+i*13
            const passes=Array.from({length:mode?3:1},()=>{
                const input=buffer(data.length,U.STORAGE|U.COPY_DST)
                const output=buffer(bytes,U.STORAGE|U.COPY_SRC|U.COPY_DST)
                return {input,output,group:bind(0,[input,output])}
            })
            if(mode){
                // A rejected request leaves all output words untouched.
                const {input,output,group}=passes[0]
                const sentinel=new Uint32Array(bytes/4).fill(0xdeadbeef)
                for(const [k,offset] of [[0,0],[15,0],[8,14]]){
                    meta[2]=offset
                    meta[9]=k
                    host.GPUQueue_writeBuffer(queue,input,0,data)
                    host.GPUQueue_writeBuffer(queue,output,0,sentinel)
                    const enc=host.GPUDevice_createCommandEncoder(d)
                    host.GPUCommandEncoder_clearBuffer(enc,status)
                    const pass=host.GPUCommandEncoder_beginComputePass(enc)
                    host.GPUComputePassEncoder_setPipeline(pass,pipeline)
                    host.GPUComputePassEncoder_setBindGroup(pass,0,group)
                    host.GPUComputePassEncoder_setBindGroup(pass,1,flags)
                    host.GPUComputePassEncoder_dispatchWorkgroups(pass,Math.ceil(lanes/64))
                    host.GPUComputePassEncoder_end(pass)
                    host.GPUCommandEncoder_copyBufferToBuffer(enc,output,0,reader,0,bytes)
                    host.GPUCommandEncoder_copyBufferToBuffer(enc,status,0,reader,bytes,4)
                    host.GPUQueue_submit(queue,[host.GPUCommandEncoder_finish(enc)])
                    await host.GPUBuffer_mapAsync(reader,GPUMapMode.READ)
                    try{
                        const words=new Uint32Array(host.GPUBuffer_getMappedRange(reader))
                        const fault=words[bytes/4]
                        if(!fault||sentinel.some((x,i)=>x!==words[i]))throw Error('invalid publication')
                        refusals.push({k,offset,fault})
                    }finally{host.GPUBuffer_unmap(reader)}
                }
            }
            jobs.push(async(k,round)=>{
                const ends=mode?paths[k-1]:[15]
                const begin=performance.now()
                const enc=host.GPUDevice_createCommandEncoder(d)
                host.GPUCommandEncoder_clearBuffer(enc,status)
                for(const [i,{input,output,group}] of passes.entries()){
                    meta[2]=i?ends[i-1]:0
                    if(mode)meta[9]=k
                    host.GPUQueue_writeBuffer(queue,input,0,i?meta:data)
                    if(i)host.GPUCommandEncoder_copyBufferToBuffer(enc,passes[i-1].output,0,input,header,bytes)
                    host.GPUCommandEncoder_clearBuffer(enc,output)
                    const pass=host.GPUCommandEncoder_beginComputePass(enc,{timestampWrites:{
                        querySet,beginningOfPassWriteIndex:2*i,endOfPassWriteIndex:2*i+1}})
                    host.GPUComputePassEncoder_setPipeline(pass,pipeline)
                    host.GPUComputePassEncoder_setBindGroup(pass,0,group)
                    host.GPUComputePassEncoder_setBindGroup(pass,1,flags)
                    host.GPUComputePassEncoder_dispatchWorkgroups(pass,Math.ceil(lanes/64))
                    host.GPUComputePassEncoder_end(pass)
                    host.GPUCommandEncoder_copyBufferToBuffer(enc,output,0,reader,i*bytes,bytes)
                }
                const n=passes.length
                enc.resolveQuerySet(querySet,0,2*n,times,0)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,times,0,reader,3*bytes,16*n)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,status,0,reader,3*bytes+48,4)
                host.GPUQueue_submit(queue,[host.GPUCommandEncoder_finish(enc)])
                await host.GPUBuffer_mapAsync(reader,GPUMapMode.READ)
                try{
                    const result=host.GPUBuffer_getMappedRange(reader)
                    const ms=performance.now()-begin
                    if(new Uint32Array(result,3*bytes+48)[0])throw Error('Fe fault')
                    const times=new BigUint64Array(result,3*bytes,2*n)
                    const ns=ends.map((_,i)=>Number(times[2*i+1]-times[2*i]))
                    if(ns.some(x=>x<=0))throw Error('timestamp')
                    const span=Number(times[2*n-1]-times[0])
                    for(const [i,end] of ends.entries()){
                        const digest=await crypto.subtle.digest('SHA-256',result.slice(i*bytes,(i+1)*bytes))
                        const hex=Array.from(new Uint8Array(digest),b=>b.toString(16).padStart(2,'0')).join('')
                        if(hex!==expected[end-1])throw Error('digest mismatch at '+end)
                    }
                    if(round>=0)samples.push({mode,k,round,ends,ms,ns,span})
                }finally{host.GPUBuffer_unmap(reader)}
            })
        }
        for(let round=-1;round<4;round++)for(let j=1;j<=14;j++){
            const k=round%2?15-j:j
            for(const mode of (j+round)%2?[0,1]:[1,0])await jobs[mode](k,round)
        }
        return {vendor,architecture,hashes,lanes,paths,samples,refusals}
    }finally{host.GPUDevice_destroy(d)}
}
