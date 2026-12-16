// Transport for an immutable frame request. All WebGPU calls use the
// generated catalog bindings. Reuse the pipeline across requests.
async function openOrbit(wasm, code, preview=[], lazy=false, useOpening=false, repairShader=null, tileShaders=null) {
    const port=wordPort(()=>fe)
    let packet = []
    const {module:compiled,instance:{exports:fe}} = await WebAssembly.instantiate(wasm,{env:{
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
    async function compile(source,entry='main') {
        host.GPUDevice_pushErrorScope(d,'validation')
        let pipeline,err
        try{
            const module=host.GPUDevice_createShaderModule(d,host.GPUShaderModuleDescriptor_make_code(source))
            const stage=host.GPUProgrammableStage_make_module_entryPoint(module,entry)
            pipeline=await host.GPUDevice_createComputePipelineAsync(d,
                host.GPUComputePipelineDescriptor_make_layout_compute('auto',stage))
        }finally{err=await host.GPUDevice_popErrorScope(d)}
        if(err) throw Error(err.message)
        return pipeline
    }
    // Keep at most one compiler request in flight on mobile. The page
    // installs its camera before warming the first pipeline. Validation
    // scopes for preparation and dispatch must never overlap.
    const sources=[code,...preview],pipelines=[]
    const names=['perturbation','horizontal blur','vertical blur','fade']
    const repairs=new Set()
    let closed=false,preparing,retry
    function close(){
        if(!closed){closed=true;retry?.stop('Orbit closed');for(const port of repairs)port.stop('Orbit closed');host.GPUDevice_destroy(d)}
    }
    async function prepare(count,progress=()=>{}){
        if(count>sources.length)throw Error('Missing Orbit pass')
        while(pipelines.length<count){
            if(closed)throw Error('Orbit closed')
            if(!preparing){
                const id=pipelines.length
                progress(id+1,sources.length,names[id])
                preparing=compile(sources[id]).then(pipeline=>{
                    if(closed)throw Error('Orbit closed')
                    pipelines.push(pipeline)
                }).catch(error=>{
                    throw Error('Orbit '+names[id]+' pipeline failed · '+error.message)
                }).finally(()=>{preparing=undefined})
            }
            await preparing
        }
    }
    if(!lazy)try{await prepare(sources.length)}catch(error){close();throw error}
    const bind = (pipeline,i,bs)=>host.GPUDevice_createBindGroup(d,
        host.GPUBindGroupDescriptor_make_layout_entries(
            host.GPUComputePipeline_getBindGroupLayout(pipeline,i),bs.map((b,j)=>
                host.GPUBindGroupEntry_make_binding_resource(j,host.GPUBufferBinding_make_buffer(b)))))
    function dispatch(enc,operation,arena,status,n) {
        packet=[]
        const count=fe.orbit_dispatch(operation,n)
        const words=packet
        let pc=0
        if(!count)throw Error('Invalid pixel dispatch')
        for(let i=0;i<count;i++){
            const size=words[pc++],slots=words.slice(pc,pc+size).map(k=>arena[k])
            pc+=size
            const [select,id,first,a,x,second,b,y,send,groups,end]=words.slice(pc,pc+11)
            pc+=11
            const pipeline=pipelines[id]
            if(!size||size>arena.length||slots.some(v=>!v)||!pipeline||
                select!==1||first!==2||a!==0||x!==0||second!==2||b!==1||y!==1||
                send!==3||!groups||groups>65535||end!==4)throw Error('Invalid compute pass')
            const pass=host.GPUCommandEncoder_beginComputePass(enc)
            host.GPUComputePassEncoder_setPipeline(pass,pipeline)
            host.GPUComputePassEncoder_setBindGroup(pass,a,bind(pipeline,a,slots))
            host.GPUComputePassEncoder_setBindGroup(pass,b,bind(pipeline,b,[status]))
            host.GPUComputePassEncoder_dispatchWorkgroups(pass,groups)
            host.GPUComputePassEncoder_end(pass)
        }
        if(pc!==words.length)throw Error('Trailing compute commands')
    }
    // Each suspended read owns its own reader and ticket. No Wasm log
    // or view is retained while another profile can use the instance.
    let ready=2
    async function readback(reader,bytes,epoch,current,record){
        packet=[]
        const ticket=fe.orbit_queue_issue(ready,bytes)>>>0
        const [submit,slot,map,mode,offset,length]=packet
        if(!ticket||packet.length!==6||submit!==1||slot!==0||map!==2||
            mode!==GPUMapMode.READ||offset!==0||length!==bytes)
            throw Error('Invalid readback request')
        ready=ticket+1
        return port.readback(reader,ticket,mode,offset,length,async()=>{
            host.GPUDevice_pushErrorScope(d,'validation')
            let error
            try{
                const enc=host.GPUDevice_createCommandEncoder(d)
                record(enc)
                host.GPUQueue_submit(queue,[host.GPUCommandEncoder_finish(enc)])
            }finally{error=await host.GPUDevice_popErrorScope(d)}
            if(error)throw Error(error.message)
        },(reply,range)=>{
            packet=[]
            const next=reply(!!range,epoch,current())
            if(!range){
                if(packet.length||next)throw Error('Invalid rejection')
                return
            }
            if(packet.length!==1||packet[0]!==3)throw Error('Invalid unmap request')
            if(next!==ticket+1)throw Error('Superseded')
            return new Uint32Array(range()).slice()
        })
    }
    function arena(){
        const owned=[]
        function allocate(size,usage){
            const b=buffer(size,usage)
            owned.push(b)
            return b
        }
        function close(){
            while(owned.length)host.GPUBuffer_destroy(owned.pop())
        }
        return {allocate,close}
    }
    // One owner per view. The coarse image and the sharp upload stay
    // resident across ticks. Only the image being presented comes back.
    function transition(epoch,current) {
        const {allocate,close}=arena()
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
            const data=await readback(reader,4*n+4,epoch,current,enc=>{
                record(enc)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,output,0,reader,0,n*4)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,status,0,reader,n*4,4)
            })
            if(data[n]!==0)throw Error('Preview GPU fault '+data[n])
            return data.subarray(0,n)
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
                dispatch(enc,1,[valid,coarse,src,temp,blurred],status,n)
            })
        }
        function settle(width,height,pixels) {
            const n=width*height
            const sharp=words(width,height),src=upload(pixels),amount=words(0)
            const dst=storage(n),read=download(n)
            return async ticket=>{
                write(valid,new BigUint64Array([ticket.epoch,current()]))
                write(amount,Uint32Array.of(ticket.progress))
                const data=await run(n,dst,read,enc=>dispatch(enc,2,
                    [valid,coarse,sharp,blurred,src,amount,dst],status,n))
                return {ticket,data}
            }
        }
        return {blur,settle,close}
    }
    async function evaluate(input,n,epoch,current,region) {
        const size=4*(n+1)
        const sentinel=0xdeadbeef
        const {allocate,close}=arena()
        let words
        try {
            const src=region?.src??allocate(input.byteLength,U.STORAGE|U.COPY_DST)
            const dst=allocate(size,U.STORAGE|U.COPY_SRC|U.COPY_DST)
            const status=allocate(4,U.STORAGE|U.COPY_SRC)
            const read=allocate(size+4,U.COPY_DST|U.MAP_READ)
            words=await readback(read,size+4,epoch,current,enc=>{
                if(!region||region.upload)host.GPUQueue_writeBuffer(queue,src,0,input)
                if(region)host.GPUQueue_writeBuffer(queue,region.window,0,new Uint32Array([region.first,n,...(region.grid??[])]))
                host.GPUQueue_writeBuffer(queue,dst,0,new Uint32Array(n+1).fill(sentinel))
                if(region)dispatch(enc,3,[src,region.window,dst],status,n)
                else dispatch(enc,0,[src,dst],status,n)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,0,read,0,size)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,status,0,read,size,4)
            })
        } finally { close() }
        if(words[n]!==sentinel || words[n+1]!==0) throw Error('GPU fault or guard overwrite '+words[n+1])
        return words.subarray(0,n)
    }
    // The two banks belong to one immutable reference and range. Only
    // fault status crosses the device boundary before the last slice.
    async function resumeGrid(input,n,epoch,current,region,budget,limit,onSlice){
        const {allocate,close}=arena()
        try{
            const size=4*fe.explorer_bank_words(n)
            if(!size)throw Error('Invalid checkpoint extent')
            const bank=()=>allocate(size,U.STORAGE|U.COPY_SRC)
            let prev=bank(),next=bank()
            const status=allocate(4,U.STORAGE|U.COPY_SRC)
            const ack=allocate(4,U.COPY_DST|U.MAP_READ)
            const result=allocate(4*(n+1),U.COPY_DST|U.MAP_READ)
            for(let start=0;start<budget;){
                if(current()!==epoch)throw Error('Superseded')
                const stop=fe.explorer_stop(start,budget,limit)
                if(stop<=start||stop>budget)throw Error('Invalid checkpoint plan')
                const last=stop===budget,bytes=last?4*n:0
                const reader=last?result:ack
                const words=await readback(reader,bytes+4,epoch,current,enc=>{
                    if(!start&&region.upload)host.GPUQueue_writeBuffer(queue,region.src,0,input)
                    host.GPUQueue_writeBuffer(queue,region.window,0,new Uint32Array([region.first,n,start,stop]))
                    dispatch(enc,4,[region.src,region.window,prev,next],status,n)
                    if(last)host.GPUCommandEncoder_copyBufferToBuffer(enc,next,0,reader,0,bytes)
                    host.GPUCommandEncoder_copyBufferToBuffer(enc,status,0,reader,bytes,4)
                })
                if(words[bytes/4]!==0)throw Error('GPU checkpoint fault '+words[bytes/4])
                onSlice(start,stop)
                if(last)return words.subarray(0,n)
                const old=prev
                prev=next
                next=old
                start=stop
            }
        }finally{close()}
    }
    let cachedOpening
    async function explorer(view,maxPrefix=Infinity,epoch=1n,current=()=>epoch,
        {limit=4096,slice=0,grid,opening=useOpening,onSlice=()=>{},first=0,length=view[0]*view[0]-first,progress=()=>{}}={}) {
        const check=()=>{if(current()!==epoch)throw Error('Superseded')}
        check()
        if(![view[0],limit,first,length,slice].every(x=>Number.isSafeInteger(x)&&x>=0&&x<=0xffffffff)||
            !length||!fe.explorer_window(view[0],first,limit)||length>view[0]*view[0]-first)
            throw Error('Invalid grid window')
        if(maxPrefix!==Infinity&&(!Number.isSafeInteger(maxPrefix)||maxPrefix<0))
            throw Error('Invalid reference extent')
        const [side,budget]=view
        if(grid){
            const [columns,stride]=grid
            if(slice||maxPrefix!==0||limit<length||grid.length!==2||length>65536||
               !grid.every(n=>Number.isInteger(n)&&n>0&&n<=side)||length%columns||
               first%side+(columns-1)*stride>=side||
               Math.floor(first/side)+(length/columns-1)*stride>=side)
                throw Error('Invalid sample lattice')
        }
        const header=fe.orbit_packet_words(0)
        const stride=fe.orbit_packet_words(1)-header
        const start=performance.now()
        const edges=Math.min(maxPrefix,budget)
        let input=port.explorer_frame(0,header,header+edges*stride,stride,edges,...view)
        const prefix=(input.length-header)/stride
        let skipped=0
        if(opening){
            if(slice||maxPrefix!==0)throw Error('Opening requires a preview')
            const key=view.join(',')
            if(cachedOpening?.key!==key){
                packet=[]
                const n=fe.explorer_opening(...view)
                if(n>budget||(n?packet[0]!==n:packet.length!==0))throw Error('Invalid opening')
                cachedOpening={key,n,words:Uint32Array.from(packet)}
            }
            skipped=cachedOpening.n
            if(skipped){
                const joined=new Uint32Array(input.length+cachedOpening.words.length)
                joined.set(input)
                joined.set(cachedOpening.words,input.length)
                input=joined
            }
        }
        const sent=performance.now()
        const counts=new Uint32Array(length)
        const {allocate,close}=arena()
        let windows=0
        try{
            const src=allocate(input.byteLength,U.STORAGE|U.COPY_DST)
            const window=allocate(slice||grid?16:8,U.STORAGE|U.COPY_DST)
            for(let done=0;done<length;){
                check()
                const n=fe.explorer_window(side,first+done,Math.min(limit,length-done))
                if(!n||n>length-done)throw Error('Invalid grid plan')
                const region={src,window,grid,first:first+done,upload:done===0}
                const part=slice?await resumeGrid(input,n,epoch,current,region,budget,slice,onSlice):
                    await evaluate(input,n,epoch,current,region)
                check()
                counts.set(part,done)
                done+=n
                windows++
                progress(done,length)
            }
            check()
            return {first,counts,windows,prefix,skipped,buildMs:sent-start,dispatchMs:performance.now()-sent}
        }finally{close()}
    }
    async function previewGrid(view,epoch,current,options){
        const result=await explorer(view,0,epoch,current,options)
        const samples=result.counts
        const counts=samples.map(word=>word===0xffffffff?word:(word>>>16)&0x3fff)
        return {...result,samples,counts}
    }
    // The generated preview has no reference edges. A suspended retry
    // must keep the same camera, absolute grid index and epoch.
    async function resolvedPreview(view,epoch,current,options){
        const finish=await samplePreview(view,epoch,current,options)
        return finish()
    }
    async function samplePreview(view,epoch,current,{onRetry=()=>{},signal,defer=false,...options}={}){
        const check=()=>{
            if(closed)throw Error('Orbit closed')
            if(signal?.aborted||current()!==epoch)throw Error('Superseded')
        }
        check()
        const request=[...view]
        const active=()=>closed||signal?.aborted?0n:current()
        const result=await previewGrid(request,epoch,active,options)
        if(defer)return ()=>{check();return result}
        return ()=>resolveSamples(result,request,epoch,signal,check,onRetry,options.grid)
    }
    async function resolveSamples(result,request,epoch,signal,check,onRetry,grid){
        check()
        const {counts,samples,first}=result
        const start=performance.now()
        let retries=0
        for(let i=0;i<counts.length;i++){
            if(counts[i]===0xffffffff){
                check()
                const [width,stride]=grid??[counts.length,1]
                const index=first+stride*(i%width+Math.floor(i/width)*request[0])
                onRetry(index)
                check()
                retry??=retryPort(compiled)
                const abort=()=>retry.cancel(request)
                signal?.addEventListener('abort',abort,{once:true})
                try{
                    const sample=await retry.run(request,index,epoch)
                    check()
                    samples[i]=sample
                    counts[i]=sample===0xffffffff?sample:(sample>>>16)&0x3fff
                }finally{signal?.removeEventListener('abort',abort)}
                retries++
                if(counts[i]===0xffffffff)throw Error('Unresolved explorer pixel '+index)
            }
            if((!counts[i]&&samples[i])||counts[i]>request[1])throw Error('Invalid explorer count at '+(first+i))
        }
        check()
        return {...result,retries,retryMs:performance.now()-start}
    }
    async function colourPreview(samples,epoch,current,signal){
        const check=()=>{
            if(closed)throw Error('Orbit closed')
            if(signal?.aborted||current()!==epoch)throw Error('Superseded')
        }
        check()
        retry??=retryPort(compiled)
        const abort=()=>retry.cancel(samples)
        signal?.addEventListener('abort',abort,{once:true})
        try{
            const result=await retry.run(samples,-1,epoch)
            check()
            return result
        }finally{signal?.removeEventListener('abort',abort)}
    }
    // Sonatina checked maps bind indices, results, status and one
    // immutable environment shared by every invocation of this pass.
    // Compile once after the first preview. A failed compilation keeps
    // the original schedule for the entire frame, including every phase.
    let tilePipelines
    async function prepareTiles(){
        if(!tileShaders)return false
        tilePipelines??=(async()=>{
            const [regions,children]=await Promise.all(tileShaders.map(async file=>{
                const response=await fetch(file)
                if(!response.ok)throw Error('Missing tile shader')
                return response.text()
            }))
            return [await compile(regions,'orbit_region'),await compile(children,'orbit_child')]
        })().catch(e=>{console.warn('Orbit tile compilation failed',e);return null})
        return !!await tilePipelines
    }
    async function sampleTiles(view,epoch,current,phase){
        const [parent,child]=await tilePipelines
        const {origins,lanes}=phase,n=origins.length,size=16*n
        if(!n||size>131072||current()!==epoch||closed)throw Error('Invalid tile request')
        const {allocate,close}=arena()
        const input=data=>{
            const b=allocate(data.byteLength,U.STORAGE|U.COPY_DST)
            host.GPUQueue_writeBuffer(queue,b,0,data)
            return b
        }
        try{
            const sentinel=0xdeadbeef,bytes=4*(size+1)
            const src=input(origins),request=input(Uint32Array.of(1,4,...view))
            const params=input(Uint32Array.of(4,...view))
            const regions=input(new Uint32Array(n).fill(sentinel))
            const prior=input(new Uint32Array(n).fill(sentinel))
            const plane=()=>allocate(bytes,U.STORAGE|U.COPY_SRC|U.COPY_DST)
            const dst=plane(),status=plane(),guard=new Uint32Array(size+1).fill(sentinel)
            const read=allocate(2*bytes,U.COPY_DST|U.MAP_READ)
            const words=await readback(read,2*bytes,epoch,current,enc=>{
                const run=(pipe,count,buffers)=>{
                    const pass=host.GPUCommandEncoder_beginComputePass(enc)
                    host.GPUComputePassEncoder_setPipeline(pass,pipe)
                    host.GPUComputePassEncoder_setBindGroup(pass,0,bind(pipe,0,buffers))
                    host.GPUComputePassEncoder_dispatchWorkgroups(pass,Math.ceil(count/16))
                    host.GPUComputePassEncoder_end(pass)
                }
                host.GPUQueue_writeBuffer(queue,dst,0,guard)
                host.GPUQueue_writeBuffer(queue,status,0,guard)
                run(parent,n,[src,regions,prior,request])
                run(child,size,[regions,dst,status,params,prior])
                host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,0,read,0,bytes)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,status,0,read,bytes,bytes)
            })
            if(words[size]!==sentinel||words[2*size+1]!==sentinel)throw Error('Tile guard overwrite')
            for(let i=0;i<size;i++){
                if(words[size+1+i]!==0||words[i]===sentinel)throw Error('Tile sample fault')
            }
            const samples=Uint32Array.from(lanes,i=>words[i])
            return ()=>({samples})
        }finally{close()}
    }
    let repairPipeline
    async function checkedSamples(pipeline,view,indices,epoch,current){
        const n=indices.length,bytes=(n+1)*4,sentinel=0xdeadbeef
        const {allocate,close}=arena()
        try{
            const src=allocate(n*4,U.STORAGE|U.COPY_DST)
            const params=allocate(view.length*4,U.STORAGE|U.COPY_DST)
            const plane=()=>allocate(bytes,U.STORAGE|U.COPY_SRC|U.COPY_DST)
            const dst=plane(),status=plane(),guard=new Uint32Array(n+1).fill(sentinel)
            const read=allocate(2*bytes,U.COPY_DST|U.MAP_READ)
            const words=await readback(read,2*bytes,epoch,current,enc=>{
                host.GPUQueue_writeBuffer(queue,src,0,indices)
                host.GPUQueue_writeBuffer(queue,params,0,Uint32Array.from(view))
                host.GPUQueue_writeBuffer(queue,dst,0,guard)
                host.GPUQueue_writeBuffer(queue,status,0,guard)
                const pass=host.GPUCommandEncoder_beginComputePass(enc)
                host.GPUComputePassEncoder_setPipeline(pass,pipeline)
                host.GPUComputePassEncoder_setBindGroup(pass,0,bind(pipeline,0,[src,dst,status,params]))
                host.GPUComputePassEncoder_dispatchWorkgroups(pass,Math.ceil(n/16))
                host.GPUComputePassEncoder_end(pass)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,0,read,0,bytes)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,status,0,read,bytes,bytes)
            })
            if(words[n]!==sentinel||words[2*n+1]!==sentinel)throw Error('Repair guard overwrite')
            for(let i=0;i<n;i++){
                if(words[n+1+i]!==0||words[i]===sentinel)throw Error('Repair fault at '+indices[i])
            }
            return words.subarray(0,n)
        }finally{close()}
    }
    async function repairPreview(view,holes,epoch,current,signal,paint){
        const check=()=>{
            if(closed||signal.aborted||current()!==epoch)throw Error('Superseded')
        }
        check()
        if(repairShader){
            repairPipeline??=compile(repairShader,'orbit_repair').catch(error=>{
                console.warn('Wide Orbit shader unavailable. Using Fe Wasm.',error)
                return null
            })
            const pipeline=await repairPipeline
            check()
            if(!pipeline)return repairOnCpu(view,holes,epoch,current,signal,paint)
            const pending=[]
            for(let i=0;i<holes.length;i+=4096){
                check()
                const batch=new Uint32Array(holes.slice(i,i+4096))
                const samples=await checkedSamples(pipeline,view,batch,epoch,current)
                check()
                const resolved=[],values=[]
                for(let j=0;j<batch.length;j++){
                    if(samples[j]===0xffffffff)pending.push(batch[j])
                    else {resolved.push(batch[j]);values.push(samples[j])}
                }
                if(resolved.length){
                    const result=await colourPreview(Uint32Array.from(values),epoch,current,signal)
                    check()
                    paint(resolved,result.rgba)
                }
            }
            holes=pending
        }
        if(holes.length)await repairOnCpu(view,holes,epoch,current,signal,paint)
    }
    // Disjoint absolute indices allow out-of-order completion. Keep
    // one logical processor free and release the pool after this view.
    async function repairOnCpu(view,holes,epoch,current,signal,paint){
        const lanes=Math.min(4,Math.max(1,(navigator.hardwareConcurrency||2)-1),Math.ceil(holes.length/64))
        const ports=Array.from({length:lanes},()=>retryPort(compiled))
        for(const port of ports)repairs.add(port)
        const stop=()=>{for(const port of ports)port.stop()}
        const check=()=>{
            if(closed||signal.aborted||current()!==epoch)throw Error('Superseded')
        }
        let cursor=0
        signal.addEventListener('abort',stop,{once:true})
        try{
            await Promise.all(ports.map(async port=>{
                while(cursor<holes.length){
                    check()
                    const indices=new Uint32Array(holes.slice(cursor,cursor+16))
                    cursor+=indices.length
                    const {rgba}=await port.run(indices,-1,epoch,view)
                    check()
                    paint(indices,rgba)
                }
            }))
        }finally{
            signal.removeEventListener('abort',stop)
            stop()
            for(const port of ports)repairs.delete(port)
        }
    }
    async function frame(view, maxPrefix=Infinity, progress=()=>{},epoch=1n,current=()=>epoch) {
        const request = [...view]
        const [width,height,budget] = request
        const header=fe.orbit_packet_words(0)
        const stride=fe.orbit_packet_words(1)-header
        const payload=port.orbit_frame(0,header,fe.orbit_packet_words(budget),stride,...request)
        const n=width*height
        const prefix=Math.min(fe.orbit_packet_steps(payload.length),maxPrefix)
        const input=payload.subarray(0,fe.orbit_packet_words(prefix))
        const counts=await evaluate(input,n,epoch,current)
        const pending=0xffffffff
        let retries=0
        let last=performance.now()
        const colours=new Uint32Array(n)
        const palette=Uint32Array.from({length:budget+1},(_,i)=>fe.orbit_colour(i))
        for(let i=0;i<n;i++) {
            if(counts[i]===pending) {
                if(performance.now()-last>32) {
                    progress(i,retries)
                    await new Promise(resolve=>setTimeout(resolve,0))
                    last=performance.now()
                }
                retries++
                counts[i]=fe.orbit_retry(...request,i)
            }
            const count=counts[i]
            if(count===pending) throw Error('Unresolved pixel '+i+' at precision limit')
            if(count>budget) throw Error('Invalid pixel count '+count+' at '+i)
            colours[i]=palette[count]
        }
        return {width,height,counts,colours,retries,prefix}
    }
    // Preserve the submitted ticket across the asynchronous GPU readback.
    async function submit(view,epoch,first,progress,current) {
        const pixels=await frame(view,Infinity,progress,epoch,current)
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
    return {...(port.explorer_frame?{explorer,previewGrid,samplePreview,resolvedPreview,colourPreview,repairPreview,prepareTiles,sampleTiles}:{frame,submit}),transition,focus,level,move,band,prepare,close,
        vendor:adapter.info.vendor,architecture:adapter.info.architecture}
}
