// Run on Orbit in Chromium. This diagnostic deliberately measures the
// arithmetic floor separately from the live, checked renderer. The f32
// kernel has no right to publish pixels. It only supplies a comparison.
async (mode='compare')=>{
    const width=2048,height=1082,firstRow=(width-height)/2
    const camera='v2.000003403b449ba6941dc26ce4e898babe03d40780000000c3eaa82f7792a4391d74579600000000'
    async function referenceRate(){
        const adapter=await navigator.gpu.requestAdapter()
        const device=await adapter.requestDevice({requiredFeatures:['timestamp-query']})
        const queue=device.queue,U=GPUBufferUsage
        const allocate=(size,usage)=>device.createBuffer({size,usage})
        try{
            const bytes=width*height*4
            const output=allocate(bytes,U.STORAGE|U.COPY_SRC)
            const read=allocate(bytes,U.COPY_DST|U.MAP_READ)
            const querySet=device.createQuerySet({type:'timestamp',count:2})
            const resolve=allocate(16,U.QUERY_RESOLVE|U.COPY_SRC)
            const time=allocate(16,U.MAP_READ|U.COPY_DST)
            const code=`@group(0) @binding(0) var<storage,read_write> out:array<u32>;
@compute @workgroup_size(16,8) fn main(@builtin(global_invocation_id) id:vec3u){
    if(id.y>=1082u){return;}
    let c=vec2f(-0.7422459143898855,0.11505649016869285)
        +(vec2f(id.xy)-vec2f(1023.5,540.5))*vec2f(0.003/1024.,-0.003/1024.);
    var x=0.;var y=0.;var k=0u;
    for(;k<832u;k++){
        let xx=x*x;let yy=y*y;
        if(xx+yy>4.){break;}
        y=2.*x*y+c.y;
        x=xx-yy+c.x;
    }
    out[id.x+id.y*2048u]=select(0u,k,x*x+y*y>4.);
}`
            const pipeline=await device.createComputePipelineAsync({
                layout:'auto',compute:{module:device.createShaderModule({code})}})
            const group=device.createBindGroup({layout:pipeline.getBindGroupLayout(0),
                entries:[{binding:0,resource:{buffer:output}}]})
            const timings=[]
            for(let run=0;run<6;run++){
                const enc=device.createCommandEncoder()
                const pass=enc.beginComputePass({timestampWrites:{
                    querySet,beginningOfPassWriteIndex:0,endOfPassWriteIndex:1}})
                pass.setPipeline(pipeline)
                pass.setBindGroup(0,group)
                pass.dispatchWorkgroups(128,136)
                pass.end()
                enc.resolveQuerySet(querySet,0,2,resolve,0)
                enc.copyBufferToBuffer(resolve,0,time,0,16)
                if(run===5)enc.copyBufferToBuffer(output,0,read,0,bytes)
                queue.submit([enc.finish()])
                await time.mapAsync(GPUMapMode.READ)
                const [start,end]=new BigUint64Array(time.getMappedRange())
                if(run)timings.push(Number(end-start)/1e6)
                time.unmap()
            }
            await read.mapAsync(GPUMapMode.READ)
            return {timings,counts:new Uint32Array(read.getMappedRange()).slice()}
        }finally{device.destroy()}
    }
    const capture=mode==='capture'?new Uint32Array(width*height):null
    const probe=mode==='compare'?await referenceRate():null
    const frame=document.createElement('iframe')
    frame.style='pointer-events:none;position:fixed;left:-3000px;top:0;width:2544px;height:1343px'
    let html=await (await fetch('/')).text()
    function replace(from,to){
        if(html.split(from).length!==2)throw Error('Unexpected viewer source near '+from)
        html=html.replace(from,()=>to)
    }
    replace('new URLSearchParams(location.hash.slice(1))',"new URLSearchParams('orbit="+camera+"')")
    replace('new URLSearchParams(location.search)','new URLSearchParams()')
    // Always take the compatibility path for the independent control.
    html=html.replace('tiled=width*height>=2000000','tiled=false')
    if(mode==='host'){
        const start='async function evaluate(input,n,epoch,current,region) {'
        replace(start,start+'return new Uint32Array(n);')
    }
    const marker='if(value.samples[k]===0xffffffff)holes.push(slot)'
    replace(marker,'window.measure(slot,value.samples[k]);'+marker)
    frame.srcdoc=html
    document.body.append(frame)
    let compared=0,pending=0,disagree=0,classification=0
    const win=frame.contentWindow
    win.measure=(slot,word)=>{
        if(capture){
            const i=slot-width*firstRow
            if(i<0||i>=capture.length)throw Error('Wrong crop')
            capture[i]=word
            compared++
        }
        if(word===0xffffffff){pending++;return}
        if(!probe)return
        const got=probe.counts[slot-width*firstRow],expected=word>>>16&16383
        if(got===undefined)throw Error('Invalid crop')
        compared++
        if(got!==expected)disagree++
        if(!got!==!expected)classification++
    }
    try{
        for(let i=0;i<600;i++){
            await new Promise(resolve=>setTimeout(resolve,50))
            const doc=win.document
            if(doc.querySelector('canvas')?.dataset.remaining==='1'){
                if(capture){
                    if(compared!==capture.length)throw Error('Incomplete frame')
                    return capture
                }
                if(probe&&compared+pending!==width*height)throw Error('Incomplete frame')
                return {mode,view:doc.querySelector('small').textContent,status:doc.querySelector('output').textContent,
                    compared,pending,disagree,classification,gpuMs:probe?.timings}
            }
        }
        throw Error('Incomplete frame after 30 seconds')
    }finally{frame.remove()}
}
