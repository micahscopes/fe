// Hardware replay. Validate every cut against Fe's graph and Wasm pair,
// then check the complete transform with the independent BigInt oracle.
async function checkPass({key,command,schedule,plan,graph,pair}) {
    const n=65536, bytes=n*4, p=2013265921n, R=1n<<32n
    const scaled=x=>Number(BigInt(x)*R%p)
    const trap=()=>{throw Error('Unexpected Fe host call')}
    const load=async b64=>(await WebAssembly.instantiate(
        Uint8Array.from(atob(b64),x=>x.charCodeAt(0)),
        {env:{__fe_revert:trap,receive_input:trap,sys_wasm_log_u64:trap}})).instance.exports
    const {graph_word}=await load(graph)
    const {weighted_component}=await load(pair)
    const powers=new Uint32Array(n)
    let w=1n
    for(let i=0;i<n;i++,w=w*1421947380n%p) powers[i]=scaled(w)
    const params=new Uint32Array(n*16)
    const destinations=new Uint32Array(n*16)
    for(let d=0;d<16;d++) for(let i=0;i<n/2;i++) {
        for(let side=0;side<2;side++) {
            const at=d*n+i+side*(n/2)
            const exponent=graph_word(command,schedule,d,i,4+side)>>>0
            const slot=graph_word(command,schedule,d,i,2+side)>>>0
            if(exponent>=n || slot>=n) throw Error('Invalid graph entry')
            params[at]=powers[exponent]
            destinations[at]=slot
        }
    }
    function expected(input) {
        const cuts=new Uint32Array(n*16)
        for(let d=0;d<16;d++) {
            const prev=d?cuts.subarray((d-1)*n,d*n):input
            for(let i=0;i<n/2;i++) {
                const a=d*n+i,b=a+n/2
                for(let side=0;side<2;side++)
                    cuts[d*n+destinations[side?b:a]]=weighted_component(
                        prev[i],prev[i+n/2],params[a],params[b],side)
            }
        }
        return cuts
    }
    const adapter=await host.GPU_requestAdapter(host.Navigator_get_gpu(navigator))
    const device=await host.GPUAdapter_requestDevice(adapter)
    const q=host.GPUDevice_get_queue(device), U=GPUBufferUsage
    const buffer=(size,usage)=>host.GPUDevice_createBuffer(device,
        host.GPUBufferDescriptor_make_size_usage(size,usage))
    const src=buffer(bytes,U.COPY_DST|U.STORAGE)
    const read=buffer(16*bytes,U.MAP_READ|U.COPY_DST)
    const stage=async (pass,mode)=>{
        const module=host.GPUDevice_createShaderModule(device,
            host.GPUShaderModuleDescriptor_make_code(pass[mode]))
        const desc=host.GPUProgrammableStage_make_module_entryPoint(module,undefined)
        const pipe=await host.GPUDevice_createComputePipelineAsync(device,
            host.GPUComputePipelineDescriptor_make_layout_compute('auto',desc))
        const rows=mode==='trace'?pass.width:pass.cuts.length
        const dst=buffer(rows*bytes,U.STORAGE|U.COPY_SRC|U.COPY_DST)
        const factors=buffer(pass.width*bytes,U.STORAGE|U.COPY_DST)
        host.GPUQueue_writeBuffer(q,factors,0,params.subarray(pass.start*n,(pass.start+pass.width)*n))
        const entries=[src,dst,factors].map((b,i)=>host.GPUBindGroupEntry_make_binding_resource(i,
            host.GPUBufferBinding_make_buffer(b)))
        const group=host.GPUDevice_createBindGroup(device,host.GPUBindGroupDescriptor_make_layout_entries(
            host.GPUComputePipeline_getBindGroupLayout(pipe,0),entries))
        return {pipe,group,dst,rows,width:pass.width}
    }
    const report={key,vendor:adapter.info.vendor,architecture:adapter.info.architecture,
        widths:plan.map(x=>x.width),trace:0,scheduled:0,published:plan.flatMap(x=>x.cuts.map(i=>x.start+i+1)),vectors:0}
    try {
        host.GPUDevice_pushErrorScope(device,'validation')
        const modes={}
        for(const mode of ['trace','scheduled']) modes[mode]=await Promise.all(plan.map(x=>stage(x,mode)))
        const error=await host.GPUDevice_popErrorScope(device)
        if(error) throw Error(error.message)
        for(const xs of variedInputs(n)) {
            const input=Uint32Array.from(xs,scaled)
            const cuts=expected(input)
            const want=Uint32Array.from(reference(xs),scaled)
            for(let i=0;i<n;i++) if(want[i]!==cuts[15*n+i]) throw Error('Wasm vs BigInt at '+i)
            for(const [mode,passes] of Object.entries(modes)) {
                host.GPUDevice_pushErrorScope(device,'validation')
                host.GPUQueue_writeBuffer(q,src,0,input)
                const enc=host.GPUDevice_createCommandEncoder(device)
                let offset=0
                for(const {pipe,group,dst,rows,width} of passes) {
                    host.GPUQueue_writeBuffer(q,dst,0,new Uint32Array(n*rows).fill(0xffffffff))
                    const pass=host.GPUCommandEncoder_beginComputePass(enc)
                    host.GPUComputePassEncoder_setPipeline(pass,pipe)
                    host.GPUComputePassEncoder_setBindGroup(pass,0,group)
                    // Deliberately launch one extra workgroup to test the uniform guard.
                    host.GPUComputePassEncoder_dispatchWorkgroups(pass,(n>>width)+1)
                    host.GPUComputePassEncoder_end(pass)
                    host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,(rows-1)*bytes,src,0,bytes)
                    host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,0,read,offset,rows*bytes)
                    offset+=rows*bytes
                }
                host.GPUQueue_submit(q,[host.GPUCommandEncoder_finish(enc)])
                const error=await host.GPUDevice_popErrorScope(device)
                if(error) throw Error(error.message)
                await host.GPUBuffer_mapAsync(read,GPUMapMode.READ)
                const values=new Uint32Array(host.GPUBuffer_getMappedRange(read)).slice()
                host.GPUBuffer_unmap(read)
                let at=0
                for(const {start,width,cuts:published} of plan) {
                    for(let d=start;d<start+width;d++) {
                        if(mode!=='trace'&&!published.includes(d-start)) continue
                        for(let i=0;i<n;i++,at++) if(values[at]!==cuts[d*n+i])
                            throw Error([key,mode,report.vectors,d,i,values[at],cuts[d*n+i]].join(' '))
                    }
                }
                report[mode]+=at
            }
            report.vectors++
        }
        return report
    } finally { host.GPUDevice_destroy(device) }
}
