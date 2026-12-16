// Transport for an immutable frame request. All WebGPU calls use the
// generated catalog bindings. Reuse the pipeline across requests.
async function openOrbit(wasm, code, preview=[]) {
    const port=wordPort(()=>fe)
    let packet = []
    const {instance:{exports:fe}} = await WebAssembly.instantiate(wasm,{env:{
        ...port.imports,
        sys_wasm_log_u64:n=>packet.push(Number(n)),
        __fe_revert(){ throw Error('Fe frame rejected') },
    }})
    const adapter = await host.GPU_requestAdapter(host.Navigator_get_gpu(navigator))
    if(!adapter || adapter.info.isFallbackAdapter) throw Error('Hardware WebGPU required')
    const d = await host.GPUAdapter_requestDevice(adapter)
    const queue = host.GPUDevice_get_queue(d)
    const buffer = (size,usage)=>host.GPUDevice_createBuffer(d,
        host.GPUBufferDescriptor_make_size_usage(size,usage))
    const U = GPUBufferUsage
    async function compile(source) {
        host.GPUDevice_pushErrorScope(d,'validation')
        const module = host.GPUDevice_createShaderModule(d,host.GPUShaderModuleDescriptor_make_code(source))
        const stage = host.GPUProgrammableStage_make_module_entryPoint(module,'main')
        const pipeline = await host.GPUDevice_createComputePipelineAsync(d,
            host.GPUComputePipelineDescriptor_make_layout_compute('auto',stage))
        const err = await host.GPUDevice_popErrorScope(d)
        if(err) throw Error(err.message)
        return pipeline
    }
    let pipe
    const stages=[]
    try {
        pipe=await compile(code)
        for(const source of preview)stages.push(await compile(source))
    } catch(e) { host.GPUDevice_destroy(d); throw e }
    const bind = (pipeline,i,bs)=>host.GPUDevice_createBindGroup(d,
        host.GPUBindGroupDescriptor_make_layout_entries(
            host.GPUComputePipeline_getBindGroupLayout(pipeline,i),bs.map((b,j)=>
                host.GPUBindGroupEntry_make_binding_resource(j,host.GPUBufferBinding_make_buffer(b)))))
    function dispatch(enc,pipeline,slots,status,n) {
        const pass=host.GPUCommandEncoder_beginComputePass(enc)
        host.GPUComputePassEncoder_setPipeline(pass,pipeline)
        host.GPUComputePassEncoder_setBindGroup(pass,0,bind(pipeline,0,slots))
        host.GPUComputePassEncoder_setBindGroup(pass,1,bind(pipeline,1,[status]))
        host.GPUComputePassEncoder_dispatchWorkgroups(pass,Math.ceil(n/64)+1)
        host.GPUComputePassEncoder_end(pass)
    }
    // One owner per view. The coarse image and the sharp upload stay
    // resident across ticks. Only the image being presented comes back.
    function transition(epoch,current) {
        const owned=[]
        function allocate(size,usage) {
            const b=buffer(size,usage)
            owned.push(b)
            return b
        }
        const write=(b,data)=>host.GPUQueue_writeBuffer(queue,b,0,data)
        function upload(data) {
            const b=allocate(data.byteLength,U.STORAGE|U.COPY_DST)
            write(b,data)
            return b
        }
        const words=(...values)=>upload(Uint32Array.of(...values))
        const storage=n=>allocate(4*n,U.STORAGE|U.COPY_SRC)
        const download=n=>allocate(4*n+4,U.COPY_DST|U.MAP_READ)
        async function run(n,output,reader,record) {
            host.GPUDevice_pushErrorScope(d,'validation')
            const enc=host.GPUDevice_createCommandEncoder(d)
            record(enc)
            host.GPUCommandEncoder_copyBufferToBuffer(enc,output,0,reader,0,n*4)
            host.GPUCommandEncoder_copyBufferToBuffer(enc,status,0,reader,n*4,4)
            host.GPUQueue_submit(queue,[host.GPUCommandEncoder_finish(enc)])
            const err=await host.GPUDevice_popErrorScope(d)
            if(err)throw Error(err.message)
            await host.GPUBuffer_mapAsync(reader,GPUMapMode.READ)
            try {
                const data=new Uint32Array(host.GPUBuffer_getMappedRange(reader))
                if(data[n]!==0)throw Error('Preview GPU fault '+data[n])
                return data.slice(0,n)
            } finally { host.GPUBuffer_unmap(reader) }
        }
        let valid,status,coarse,blurred
        async function blur(width,height,pixels) {
            const n=width*height
            valid=upload(new BigUint64Array([epoch,current()]))
            status=storage(1)
            coarse=words(width,height)
            const src=upload(pixels),temp=storage(n)
            blurred=storage(n)
            return run(n,blurred,download(n),enc=>{
                dispatch(enc,stages[0],[valid,coarse,src,temp],status,n)
                dispatch(enc,stages[1],[valid,coarse,temp,blurred],status,n)
            })
        }
        function settle(width,height,pixels) {
            const n=width*height
            const sharp=words(width,height),src=upload(pixels),amount=words(0)
            const dst=storage(n),read=download(n)
            return async ticket=>{
                write(valid,new BigUint64Array([ticket.epoch,current()]))
                write(amount,Uint32Array.of(ticket.progress))
                const data=await run(n,dst,read,enc=>dispatch(enc,stages[2],
                    [valid,coarse,sharp,blurred,src,amount,dst],status,n))
                return {ticket,data}
            }
        }
        function close(){for(const b of owned.splice(0))host.GPUBuffer_destroy(b)}
        return {blur,settle,close}
    }
    async function frame(view, maxPrefix=Infinity, progress=()=>{}) {
        const request = [...view]
        const [width,height,budget] = request
        const header=fe.orbit_packet_words(0)
        const stride=fe.orbit_packet_words(1)-header
        const payload=port.orbit_frame(0,header,fe.orbit_packet_words(budget),stride,...request)
        const n=width*height
        const prefix=Math.min(fe.orbit_packet_steps(payload.length),maxPrefix)
        const input=payload.subarray(0,fe.orbit_packet_words(prefix))
        const size=4*(n+1)
        const sentinel=0xdeadbeef
        const src=buffer(input.byteLength,U.STORAGE|U.COPY_DST)
        const dst=buffer(size,U.STORAGE|U.COPY_SRC|U.COPY_DST)
        const status=buffer(4,U.STORAGE|U.COPY_SRC)
        const read=buffer(size+4,U.COPY_DST|U.MAP_READ)
        try {
        host.GPUDevice_pushErrorScope(d,'validation')
        host.GPUQueue_writeBuffer(queue,src,0,input)
        host.GPUQueue_writeBuffer(queue,dst,0,new Uint32Array(n+1).fill(sentinel))
        const enc=host.GPUDevice_createCommandEncoder(d)
        dispatch(enc,pipe,[src,dst],status,n)
        host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,0,read,0,size)
        host.GPUCommandEncoder_copyBufferToBuffer(enc,status,0,read,size,4)
        host.GPUQueue_submit(queue,[host.GPUCommandEncoder_finish(enc)])
        const err=await host.GPUDevice_popErrorScope(d)
        if(err) throw Error(err.message)
        await host.GPUBuffer_mapAsync(read,GPUMapMode.READ)
        const words=new Uint32Array(host.GPUBuffer_getMappedRange(read)).slice()
        host.GPUBuffer_unmap(read)
        if(words[n]!==sentinel || words[n+1]!==0) throw Error('GPU fault or guard overwrite '+words[n+1])
        const counts=words.subarray(0,n)
        let retries=0
        let last=performance.now()
        const colours=new Uint32Array(n)
        const palette=Uint32Array.from({length:budget+1},(_,i)=>fe.orbit_colour(i))
        for(let i=0;i<n;i++) {
            if(counts[i]===0xffffffff) {
                if(performance.now()-last>32) {
                    progress(i,retries)
                    await new Promise(resolve=>setTimeout(resolve,0))
                    last=performance.now()
                }
                retries++
                counts[i]=fe.orbit_retry(...request,i)
            }
            if(counts[i]>budget) throw Error('Unresolved pixel '+i)
            colours[i]=palette[counts[i]]
        }
        return {width,height,counts,colours,retries,prefix}
        } finally {
            for(const b of [src,dst,status,read])host.GPUBuffer_destroy(b)
        }
    }
    // Preserve the submitted ticket across the asynchronous GPU readback.
    async function submit(view,epoch,first,progress) {
        const pixels=await frame(view,Infinity,progress)
        return {...pixels,epoch,first}
    }
    function capture(fn,...args) {
        packet=[]
        fn(...args)
        return packet
    }
    const level=(view,target)=>fe.orbit_level(target,view[3])
    const move=(view,from,to,step)=>capture(fe.orbit_move,...view,from,to,Math.max(8,Math.min(96,view[3]+step)))
    const band=(view,level,row,rows)=>capture(fe.orbit_band,...view,level,row,rows)
    function focus(view,index) {
        packet=[]
        fe.orbit_focus(...view,index)
        return packet
    }
    return {frame,transition,submit,focus,level,move,band,close:()=>host.GPUDevice_destroy(d),
        vendor:adapter.info.vendor,architecture:adapter.info.architecture}
}
