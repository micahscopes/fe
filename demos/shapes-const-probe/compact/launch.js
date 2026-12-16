// Generated WebGPU method bindings. Fe owns the profiles, command stream, launch
// geometry, input data and output validation. Await each individual reply.
async function runProfiles(assets,options,selection) {
    const wasm=Uint8Array.from(atob(assets.wasm),c=>c.charCodeAt(0))
    let words=[]
    const port=wordPort(()=>fe)
    const {instance:{exports:fe}}=await WebAssembly.instantiate(wasm,{env:{
        __fe_revert(){throw Error('Fe rejected the request.')},
        ...port.imports,
        sys_wasm_log_u64(x){
            if(x<0n || x>0xffffffffn || words.length>=65536) throw Error('Invalid Fe message.')
            words.push(Number(x))
        }
    }})
    const draw=(command,schedule,cursor,event,value)=>{
        words=[]
        const next=fe.graph_event(command,schedule,cursor,event,value)>>>0
        const sep=words.indexOf(0,1)
        if(next===0xffffffff||words.length>16384||sep<2||sep===words.length-1||
            words.slice(1).some(x=>x>127))throw Error('Invalid graph frame.')
        return {next,index:words[0],status:String.fromCharCode(...words.slice(1,sep)),
            html:String.fromCharCode(...words.slice(sep+1))}
    }
    const guard=0xdeadbeef,profiles=new Map()
    for(const option of options){
        const entry=fe[option.dataset.entry]
        words=[]
        const count=entry(0,-1,0,guard)>>>0
        if(count<1||count>16||words.length!==3) throw Error('Invalid profile.')
        const [command,n,setupGroups]=words
        if(profiles.has(command))throw Error('Duplicate profile.')
        profiles.set(command,{command,n,setupGroups,count,option})
    }
    const names=new Map([...profiles].map(([command,p])=>[command,p.option.value]))
    const selected=selection&&[...profiles.values()].find(p=>p.option.value===selection.name)
    if(selection&&!selected)throw Error('Unknown selected profile.')
    let adapter,device,loss,receipt,failure
    const live=()=>{if(loss)throw loss}
    let state=fe.device_step(0,1)
    let released=false
    try{
        while(state&&state!==7){
            let ok=1
            try{
                switch(state&255){
                case 1:
                    adapter=await host.GPU_requestAdapter(host.Navigator_get_gpu(navigator))
                    if(adapter===null){
                        ok=2
                        failure=Error('No WebGPU adapter available.')
                    }else if(!adapter)throw Error('Invalid adapter reply.')
                    break
                case 2:
                    device=await host.GPUAdapter_requestDevice(adapter)
                    if(!device)throw Error('Invalid device reply.')
                    host.GPUDevice_get_lost(device).then(info=>{
                        if(!released)loss=Error('WebGPU device lost. '+host.GPUDeviceLostInfo_get_message(info))
                    })
                    break
                case 3: host.GPUDevice_pushErrorScope(device,'validation');break
                case 4: receipt=await execute();live();break
                case 5:{
                    const error=await host.GPUDevice_popErrorScope(device)
                    live()
                    if(error)throw error
                    break
                }
                case 6:
                    released=true
                    host.GPUDevice_destroy(device)
                    break
                default:throw Error('Invalid device request.')
                }
            }catch(error){
                failure??=error
                ok=0
            }
            state=fe.device_step(state,ok)
        }
        if(failure)throw failure
        if(state!==7||!released||!receipt)throw Error('Incomplete device lifetime.')
        words=[]
        const open=fe.explorer_listeners()
        const respond=(handler,button,key,index)=>{
            words=[]
            fe.explorer_respond(handler,button,key,index)
            // Keep a snapshot across draw(), which uses the same log.
            const reply=words.slice()
            let pc=0
            const cancel=reply[pc]===1
            if(cancel)pc++
            if(pc===reply.length)return {cancel}
            if(reply[pc]===4){
                const [,command,schedule,op,event]=reply
                const profile=names.get(command)
                if(cancel||reply.length!==5||op!==2||event!==0||!profile)
                    throw Error('Invalid reader request.')
                return {cancel,event,profile,command,schedule}
            }
            if(reply[pc++]!==2||!(reply[pc]<28))throw Error('Invalid render request.')
            const event=reply[pc++]
            if(pc===reply.length)return {cancel,event}
            if(reply.length!==pc+3||reply[pc]!==3||reply[pc+1]>1||reply[pc+2]>1)
                throw Error('Invalid focus request.')
            return {cancel,event,focus:reply[pc+1],preventScroll:!!reply[pc+2]}
        }
        const listeners=words.slice()
        const commands=new Map([...names].map(([command,name])=>[name,command]))
        let stateWords=[0,0,0,0]
        const menu=(op,name,record,ticket=0)=>{
            const command=op===2?0:commands.get(name)
            if(command===undefined||record&&record.command!==command)
                throw Error('Unexpected profile identity.')
            words=[]
            const action=fe.explorer_menu(...stateWords,op,command,record?.schedule??0,ticket)
            const result=action===3||action===4
            if(!action||action>5||words.length!==(result?6:4))
                throw Error('Invalid selected schedule.')
            stateWords=words.slice(0,4)
            if(!result)return {action}
            const profile=names.get(words[4])
            if(!profile||!words[5])throw Error('Unknown profile action.')
            return {action,name:profile,command:words[4],schedule:words[5],ticket:stateWords[3]}
        }
        return {...receipt,open,listeners,respond,menu}
    }finally{
        // A Wasm trap can bypass the normal release request.
        if(device&&!released)host.GPUDevice_destroy(device)
    }
    async function execute(){
        live()
        const U=GPUBufferUsage
        const compile=code=>{
            const shader=host.GPUDevice_createShaderModule(device,host.GPUShaderModuleDescriptor_make_code(code))
            const stage=host.GPUProgrammableStage_make_module_entryPoint(shader,'main')
            return host.GPUDevice_createComputePipelineAsync(device,
                host.GPUComputePipelineDescriptor_make_layout_compute('auto',stage))
        }
        const bind=(pipeline,group,buffers)=>host.GPUDevice_createBindGroup(device,
            host.GPUBindGroupDescriptor_make_layout_entries(
                host.GPUComputePipeline_getBindGroupLayout(pipeline,group),
                buffers.map((buffer,binding)=>host.GPUBindGroupEntry_make_binding_resource(
                    binding,host.GPUBufferBinding_make_buffer(buffer)))))
        const budget=3*1024*1024
        const setup={}
        words=[]
        let pending=(selected?fe.selected_batch(selected.command,budget):fe.pipeline_batch())>>>0
        const [base,expected,required]=selected?words.splice(0,3):[]
        if(selected&&(!base||!expected||!required||required>budget||
            (selection.schedule!==undefined&&(selection.command!==selected.command||selection.schedule!==expected))))
            throw Error('Invalid selected schedule.')
        const sources=[assets.base,assets.cached,assets.winner,assets.tile,
            assets.active_private,assets.active_private_round,assets.active_visible,assets.active_visible_round,
            assets.register_setup,assets.register_round,assets.axis_setup,assets.axis_first,assets.axis_second,
            assets.prefix_setup,assets.prefix_first,assets.prefix_second]
        const compiled=[], requests=[]
        const ready=1<<sources.length
        let remaining=pending-ready
        if(remaining<=0||remaining>=ready||words.length%3||(!selected&&words.length!==3*sources.length))throw Error('Incomplete pipeline batch.')
        for(let i=0;i<words.length;i+=3){
            const [source,module,slot]=words.slice(i,i+3)
            if(source!==module||!sources[source]||slot>=sources.length)
                throw Error('Invalid shader reference.')
            if(source!==slot||!(remaining&(1<<slot)))throw Error('Invalid pipeline completion.')
            remaining&=~(1<<slot)
            requests.push({source,slot})
        }
        if(remaining)throw Error('Incomplete pipeline batch.')
        // A failed compile must drain its siblings before device teardown.
        const replies=await Promise.allSettled(requests.map(async ({source,slot})=>{
            let pipeline
            try{
                pipeline=await compile(sources[source])
            }finally{
                pending=fe.pipeline_reply(pending,slot,source,pipeline?1:0)>>>0
            }
            compiled[slot]=pipeline
        }))
        live()
        const rejection=replies.find(r=>r.status==='rejected')
        if(rejection)throw rejection.reason
        if(pending!==(1<<sources.length))throw Error('Invalid pipeline completion.')
        words=[]
        if(selected){
            profiles.clear()
            profiles.set(selected.command,selected)
            words.push(selected.command,base)
        }
        const width=selected?1:fe.profile_waves(budget)
        if(!width||words.length!==2*profiles.size)throw Error('Invalid wave plan.')
        const jobs=[]
        for(let i=0;i<words.length;i+=2){
            const profile=profiles.get(words[i])
            if(!profile)throw Error('Unknown wave member.')
            profiles.delete(words[i])
            jobs.push({...profile,base:words[i+1]})
        }
        let failed
        async function run({command,n,setupGroups,count,option,base,product}){
            words=[]
            const length=product?1:fe.pipeline_range(command)
            const [start,saved]=product?[0,0]:words
            if(!product&&(words.length!==2||![0,2,4,6,8,10,13].includes(start)||
                length!==(start>=10?3:2)||saved!==+(start===13)))throw Error('Unknown shader range.')
            const pipelines=product?[product.pipeline]:compiled.slice(start,start+length)
            if(!pipelines[0]||(!selected&&pipelines.length!==length))throw Error('Missing shader.')
            const size=n*4, arena=[]
            try {
                await performProfile({command,n,setupGroups,count,option,base,pipelines,size,arena,saved,product})
            } catch(error) {
                failed??=error
            } finally {
                // Validate the complete Fe destruction stream before touching
                // a handle. The device remains the fallback on a Wasm trap.
                words=[]
                if((saved?fe.release_saved(arena.length):fe.release_buffers(arena.length))!==0||words.length!==arena.length||
                    words.some((slot,i)=>slot!==arena.length-1-i))
                    throw Error('Invalid buffer release.')
                for(const slot of words)host.GPUBuffer_destroy(arena[slot])
            }
        }
        async function performProfile({command,n,setupGroups,count,option,base,pipelines,size,arena,saved,product}){
            let queueState=base
            words=[]
            if((saved?fe.allocate_saved(n):fe.allocate_buffers(n))!==0||words.length!==(saved?21:18))throw Error('Invalid arena.')
            if(selected&&!product&&words.reduce((sum,x,i)=>sum+(i%3===1?x:0),0)!==required)
                throw Error('Unexpected arena size.')
            for(let i=0;i<words.length;i+=3){
                const [slot,bytes,usage]=words.slice(i,i+3)
                const allowed=slot===5?U.MAP_READ|U.COPY_DST:U.STORAGE|U.COPY_DST|(slot===1?0:U.COPY_SRC)
                if(slot!==arena.length||!bytes||bytes%4||bytes>size+(saved&&slot===5?12:8)||usage!==allowed)
                    throw Error('Invalid allocation.')
                arena.push(host.GPUDevice_createBuffer(device,host.GPUBufferDescriptor_make_size_usage(bytes,usage)))
            }
            const [status,config,params,first,second,read]=arena
            const buffers=[first,second]
            words=[]
            let needed=0
            if(product)fe.product_groups()
            else if(selected){
                needed=fe.selected_groups(command)
                if(!needed)throw Error('Missing binding plan.')
            }
            else if(saved)fe.saved_groups()
            else if(pipelines.length===3)fe.axis_groups()
            else fe.bind_groups()
            const handles=new Map()
            for(let pc=0;pc<words.length;){
                const [slot,pipe,layout,count]=words.slice(pc,pc+4)
                pc+=4
                const ids=words.slice(pc,pc+count)
                pc+=count
                const extra=saved&&slot===2
                if((saved&&slot===3)||handles.has(slot)||slot>8||pipe>=pipelines.length||layout>1||
                   count!==(layout?1:extra?4:3)||ids.length!==count||
                   ids.some((id,i)=>i===3?id!==6:id>=5)||new Set(ids).size!==count)
                    throw Error('Invalid binding record.')
                if(selected&&!product){
                    if(!(needed&(1<<slot))||!pipelines[pipe])throw Error('Unexpected binding.')
                    needed&=~(1<<slot)
                }
                const resources=ids.map(i=>arena[i])
                const [a,b,c]=resources
                // Check the binding contract before handing the descriptor to WebGPU.
                const valid=extra ? pipe===1&&!layout&&a===first&&b===second&&c===params : pipe===2 ? (layout ? slot===8&&a===status :
                    slot===7&&a===second&&b===first&&c===params) : layout ? slot===4+pipe&&a===status :
                    slot===6 ? pipe===0&&a===first&&b===params&&c===config :
                    slot<4&&pipe===(slot>>1)&&a===buffers[slot%2]&&buffers.includes(b)&&c===params
                if(!valid)throw Error('Wrong binding role.')
                handles.set(slot,bind(pipelines[pipe],layout,resources))
            }
            if(product ? handles.size!==2||!handles.has(0)||!handles.has(4) : selected?needed!==0 : handles.size!==(saved?8:pipelines.length===3?9:7))throw Error('Incomplete bindings.')
            const flags=[handles.get(4),handles.get(5),handles.get(8)]
            // One in-flight request per buffer set. Copy guards and status
            // before releasing any readback, even on a private transition.
            async function launch(id,group,extent,destination,vector,publication) {
                words=[]
                if(fe.record_commands(id,extent,destination,publication)!==0)
                    throw Error('Invalid command request.')
                // One encoder, a clear of the status capability, one compute
                // pass, a bounded copy list, then exactly one finish.
                const copies=publication===4?20:destination===2||publication?15:10
                if(words.length!==16+copies||words[0]!==5||words[1]!==6||
                   arena[words[2]]!==status||words[3]!==7||words.at(-1)!==8)
                    throw Error('Invalid encoder lifetime.')
                const readback=words.slice(15,-1)
                words=words.slice(4,15)
                // The operation stream cannot address objects outside this launch.
                const slots=[group,flags[id]]
                const encoder=host.GPUDevice_createCommandEncoder(device)
                host.GPUCommandEncoder_clearBuffer(encoder,status)
                const pass=host.GPUCommandEncoder_beginComputePass(encoder)
                let ended=false, dispatched=false, selected=false, mask=0
                for(let pc=0;pc<words.length;){
                    if(ended)throw Error('Operation after pass end.')
                    switch(words[pc++]){
                    case 1:{
                        const slot=words[pc++]
                        if(selected||slot!==id)throw Error('Unexpected pipeline.')
                        host.GPUComputePassEncoder_setPipeline(pass,pipelines[slot])
                        selected=true
                        break
                    }
                    case 2:{
                        const index=words[pc++], slot=words[pc++]
                        if(index!==slot||!slots[slot]||(mask & (1<<slot)))throw Error('Invalid group.')
                        host.GPUComputePassEncoder_setBindGroup(pass,index,slots[slot])
                        mask|=1<<slot
                        break
                    }
                    case 3:{
                        const x=words[pc++]
                        if(!selected||mask!==3||dispatched||x!==extent)throw Error('Invalid dispatch.')
                        host.GPUComputePassEncoder_dispatchWorkgroups(pass,x)
                        dispatched=true
                        break
                    }
                    case 4: host.GPUComputePassEncoder_end(pass); ended=true; break
                    default: throw Error('Unknown pass operation.')
                    }
                }
                if(!ended||!dispatched)throw Error('Unfinished pass.')
                words=readback
                const result=destination===2?params:buffers[destination]
                const bytes=destination===2?4:publication?size:0
                if(words.length!==copies)throw Error('Missing readback.')
                let cursor=0
                for(let pc=0;pc<words.length;pc+=5){
                    const [src,from,dst,to,length]=words.slice(pc,pc+5)
                    const source=arena[src]
                    if(source!==(pc===0?status:publication===4&&pc>=10?arena[6]:result)||arena[dst]!==read||to!==cursor||
                        length!==(pc===10?bytes:4)||from%4||from+length>host.GPUBuffer_get_size(source)||
                        (pc===15&&from!==size)||(pc===0&&from!==0)||(pc===10&&from!==(destination===2?size+4:0))||
                        (pc===5&&from!==(destination===2?0:size))||
                        to+length>host.GPUBuffer_get_size(read))throw Error('Invalid copy range.')
                    host.GPUCommandEncoder_copyBufferToBuffer(encoder,source,from,read,to,length)
                    cursor+=length
                }
                words=[]
                const ticket=fe.queue_issue(queueState,cursor)>>>0
                const [send,slot,map,mode,offset,length]=words
                if(!ticket||words.length!==6||send!==1||slot!==0||map!==2||
                    mode!==GPUMapMode.READ||offset!==0||length!==cursor)
                    throw Error('Invalid queue request.')
                queueState=ticket
                live()
                const submit=()=>{
                    host.GPUQueue_submit(host.GPUDevice_get_queue(device),[host.GPUCommandEncoder_finish(encoder)])
                }
                return port.readback(read,ticket,mode,offset,length,submit,(reply,range)=>{
                    if(!range)return // A rejected submission or map aborts this profile.
                    let fault=0xffffffff,sentinel=0,verified=0
                    try{
                        live()
                        const mapped=range()
                        const header=new Uint32Array(mapped,0,2)
                        fault=header[0]
                        sentinel=header[1]
                        if(publication===4&&new Uint32Array(mapped,size+8,1)[0]!==guard)sentinel=0
                        const value=destination===2?new Uint32Array(mapped,8,1)[0]:0
                        if(fault||sentinel!==guard)throw Error('GPU pass failed or wrote past its output.')
                        if(publication){
                            const mark=fe.arena_mark()
                            try{
                                const ptr=fe.alloc(bytes)>>>0
                                new Uint8Array(fe.memory.buffer,ptr,bytes).set(new Uint8Array(mapped,8,bytes))
                                const checked=(product?fe.product_verify(ptr,bytes):fe.browser_verify(vector,publication,ptr,bytes))>>>0
                                if(checked!==n)throw Error('Output mismatch at slot '+checked)
                            }finally{fe.arena_release(mark)}
                        }
                        verified=1
                        return {fault,sentinel,value}
                    }finally{
                        words=[]
                        queueState=reply(fault,sentinel,verified)
                        if(words.length!==1||words[0]!==3)throw Error('Stale map reply.')
                        if(verified&&!queueState)throw Error('Invalid queue completion.')
                    }
                })
            }
            // Copy the stream before a nested Wasm call replaces the log.
            // Check every role and range before delivering any writes.
            function writeBatch(records,step){
                const batch=[]
                let mask=0
                for(let i=0;i<records.length;i+=4){
                    const [slot,offset,bytes,value]=records.slice(i,i+4)
                    const buffer=arena[slot]
                    let role=0
                    if(product){
                        if(buffer===first&&!offset&&bytes===size&&value===0)role=1
                        if(buffer===params&&!offset&&bytes===size&&value===1)role=2
                        if(buffer===second&&offset===size&&bytes===4&&value===guard)role=4
                    }else if(!step){
                        if(buffer===config&&!offset&&bytes===4&&value===(fe.setup_opcode(command)>>>0))role=1
                        if(buffer===params&&!offset&&bytes===4&&value===guard)role=2
                    }else{
                        if(buffer===params&&bytes===4){
                            if(!offset&&value===step.start)role=1
                            if(offset===size+4&&value===step.radix)role=2
                        }
                        if(buffer===buffers[step.src]&&!offset&&bytes===size&&value===step.vector)role=4
                        if(buffers.includes(buffer)&&offset===size&&bytes===4&&value===guard)
                            role=buffer===first?8:16
                        if(saved&&buffer===arena[6]&&offset===size&&bytes===4&&value===guard)role=32
                    }
                    if(!role||(mask&role))throw Error('Invalid upload record.')
                    mask|=role
                    batch.push({buffer,offset,bytes,value})
                }
                const required=product?7:step?1|(step.radix?2:0)|(step.upload?(saved?60:28):0):3
                if(mask!==required)throw Error('Incomplete upload batch.')
                for(const item of batch){
                    if(item.bytes===4)item.data=Uint32Array.of(item.value)
                    else if(product)item.data=product.inputs.subarray(item.value*n,(item.value+1)*n)
                    else{
                        words=[]
                        const vector=item.value
                        item.data=port.browser_input(vector,n,n,1,vector)
                        if(words.length)throw Error('Invalid input.')
                    }
                }
                for(const {buffer,offset,data} of batch)host.GPUQueue_writeBuffer(host.GPUDevice_get_queue(device),buffer,offset,data)
            }
            if(product){
                words=[]
                fe.product_uploads()
                writeBatch(words.slice(),null)
                await launch(0,handles.get(0),product.groups,1,0,3)
                return
            }
            const steps=[]
            let schedule=0, previous={fault:0,sentinel:guard}
            for(;;){
                if(failed)break
                words=[]
                const action=fe.profile_step(command,schedule,base,queueState,
                    previous.fault,previous.sentinel)>>>0
                if(action===0&&words.length===0)break
                if(action===1&&words.length>=2){
                    if(queueState!==base||words[0]!==command||words[1]!==setupGroups)
                        throw Error('Invalid profile setup.')
                    writeBatch(words.slice(2),null)
                    const init=handles.get(6)
                    previous=await launch(0,init,setupGroups,2,0,0)
                    schedule=previous.value
                    if(selected&&schedule!==expected)throw Error('Unexpected device schedule.')
                    continue
                }
                if(action!==2||words.length<10)throw Error('Fe rejected the GPU schedule.')
                const [vector,upload,start,width,id,extent,src,dst,radix,publish]=words
                if(src>1||dst!==1-src||id>=pipelines.length||(id===2&&src!==1)||!extent||upload>1||
                    (saved&&!start ? publish!==4||id!==1||dst!==1||!upload : publish>2))
                    throw Error('Malformed launch descriptor.')
                writeBatch(words.slice(10),{vector,upload,start,src,radix})
                if(!vector)steps.push(width)
                previous=await launch(id,handles.get(id===2?7:2*id+src),extent,dst,vector,publish)
            }
            if(failed)return
            if(steps.length!==count)throw Error('Incomplete profile.')
            setup[option.value]={command,schedule,steps}
        }
        // Shared Wasm calls and log consumption are synchronous. No view or
        // log slice survives an await. Drain each wave before releasing the
        // device, including when another member throws.
        for(let i=0;i<jobs.length;i+=width){
            await Promise.all(jobs.slice(i,i+width).map(async job=>{
                try{await run(job)}catch(error){failed??=error}
            }))
            if(failed)throw failed
        }
        if(assets.product){
            if(fe.product_choice()!==assets.product.index)throw Error('Stale product profile.')
            const pipeline=await compile(assets.product.source)
            live()
            words=[]
            const groups=fe.product_inputs()
            const n=words.length/2
            if(!n||n%16||groups!==Math.ceil(n/(64*16)))throw Error('Invalid product inputs.')
            await run({n,base:2,product:{pipeline,groups,inputs:Uint32Array.from(words)}})
            if(failed)throw failed
        }
        return {draw,setup}
    }
}
