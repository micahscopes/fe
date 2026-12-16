// Run a full frame and interrupt the next one at a known in-flight band.
// Record calls to the real host transport and keep the displayed pixels intact.
async function checkEpochs(html,interruptFade=false) {
    const frame=document.createElement('iframe')
    frame.style='position:fixed;inset:0;width:1320px;height:980px;z-index:999999'
    const inject=(key,replacement)=>{
        if(html.split(key).length!==2)throw Error('Missing probe site '+key)
        html=html.replace(key,()=>replacement)
    }
    inject("const ctx=canvas.getContext('2d')", "window.record={bands:[],paint:[]};const ctx=canvas.getContext('2d')")
    inject('const band=orbit.band', 'window.record.pending={width,y};const start=performance.now();const band=orbit.band')
    inject('layer.set(result.colours,y*width)',`
        window.record.bands.push([Number(token),y,result.height,performance.now()-start])
        layer.set(result.colours,y*width)`)
    inject('ctx.putImageData(new ImageData(pixels,width,height),0,0)', 'if(token===3n)window.record.preview??=performance.now();window.record.paint.push([Number(token),width]);ctx.putImageData(new ImageData(pixels,width,height),0,0)')
    const callback=interruptFade==='callback'
    if(callback){
        inject('pending=job\n',`pending=job
            if(window.record.interrupt){
                window.record.interrupt=false
                window.record.hit={handle:job.handle}
                window.record.reset=performance.now()
                document.querySelector('#reset').click()
            }
`)
        inject('provider.cancel(job.handle)',`provider.cancel(job.handle)
            window.record.cancelled=job.handle`)
    }
    const target=callback?'false':interruptFade?'bytes===4*1792*1280+4':
        'window.record.pending.width===1792 && window.record.pending.y<=520 && window.record.pending.y+(bytes-8)/(4*1792)>520'
    inject('await host.GPUBuffer_mapAsync(read,mode,offset,length)',`
        const bytes=length
        if(window.record.interrupt && ${target}){
            window.record.interrupt=false
            window.record.hit={...window.record.pending,bytes}
            window.record.reset=performance.now()
            document.querySelector('#reset').click()
        }
        await host.GPUBuffer_mapAsync(read,mode,offset,length)
        if(window.record.reset)window.record.mapped??=performance.now()`)
    inject('paint(data)\n', 'window.record.progress??=[];window.record.progress.push([Number(token),progress]);paint(data)\n')
    inject("output.textContent='Rendering…'",`
        if(window.record.reset)window.record.resumed??=performance.now()
        output.textContent='Rendering…'`)
    frame.srcdoc=html
    document.body.append(frame)
    try{
        const w=frame.contentWindow, d=()=>frame.contentDocument
        async function ready(){
            for(let i=0;i<1500;i++){
                await new Promise(resolve=>setTimeout(resolve,20))
                const canvas=d().querySelector('canvas')
                if(canvas?.getAttribute('aria-busy')==='false'){
                    const label=d().querySelector('output').textContent
                    if(label!=='2^0× · 1792 × 1280')throw Error(label)
                    const data=canvas.getContext('2d').getImageData(0,0,canvas.width,canvas.height).data
                    const hash=await crypto.subtle.digest('SHA-256',data)
                    return Array.from(new Uint8Array(hash),x=>x.toString(16).padStart(2,'0')).join('')
                }
            }
            throw Error('Did not settle')
        }
        const digest=await ready()
        const rec=w.record, rows=rec.bands.map(b=>b[3])
        rec.interrupt=true
        const canvas=d().querySelector('canvas'), r=canvas.getBoundingClientRect()
        canvas.dispatchEvent(new w.WheelEvent('wheel',{deltaY:-120,clientX:r.left+r.width/2,clientY:r.top+r.height/2,cancelable:true}))
        if(await ready()!==digest)throw Error('Reset changed pixels')
        if(callback&&(!rec.hit||rec.cancelled!==rec.hit.handle))throw Error('Missing frame cancellation')
        if((!callback&&!rec.mapped)||!rec.resumed||!rec.preview||rec.paint.some(([token,width])=>token===2&&width===1792)||
           rec.paint.at(-1)[0]!==3)throw Error('Stale presentation or missing reset')
        if(interruptFade){
            for(const id of [1,3]){
                const amounts=rec.progress.filter(([token])=>token===id).map(([,amount])=>amount)
                if(amounts[0]!==0||amounts.at(-1)!==255||amounts.some((x,i)=>i&&x<amounts[i-1]))
                    throw Error('Incomplete or reversed fade')
            }
        }
        return {digest,progress:rec.progress,bands:rows.length,totalMs:rows.reduce((a,b)=>a+b,0),
            longestMs:Math.max(...rows),hit:rec.hit,cancelled:rec.cancelled,mapMs:callback?null:rec.mapped-rec.reset,
            previewMs:rec.preview-rec.reset,resumeMs:rec.resumed-rec.reset,paint:rec.paint}
    }finally{frame.remove()}
}

// Keep the real page, Fe camera, shader and canvas. Supply only the
// callback timestamps, so a throttled browser still exercises every blend.
async function checkFadeSamples(html){
    const frame=document.createElement('iframe')
    frame.style='position:fixed;inset:0;width:1320px;height:980px;z-index:999999'
    const times=[0,0,40,39,80,120,160]
    const expected=[0,63,127,191,255]
    function inject(site,body){
        if(html.split(site).length!==2)throw Error('Missing sample site '+site)
        html=html.replace(site,()=>body)
    }
    inject("const ctx=canvas.getContext('2d')",`
        const times=${JSON.stringify(times)}
        window.samples=[]
        window.requestAnimationFrame=callback=>{
            if(!times.length)throw Error('Clock exhausted')
            return setTimeout(()=>callback(times.shift()),0)
        }
        window.cancelAnimationFrame=clearTimeout
        const ctx=canvas.getContext('2d')`)
    inject('paint(data)\n',`paint(data)
        window.samples.push([progress,new Uint8ClampedArray(data.buffer,data.byteOffset,data.byteLength),ctx.getImageData(0,0,width,height).data])
`)
    frame.srcdoc=html
    document.body.append(frame)
    try{
        const w=frame.contentWindow
        for(let i=0;i<1500;i++){
            await new Promise(r=>setTimeout(r,20))
            if(w.document.querySelector('canvas')?.getAttribute('aria-busy')!=='false')continue
            const samples=w.samples
            if(samples.length!==expected.length||samples.some(([p],i)=>p!==expected[i]))
                throw Error('Wrong fade samples '+w.document.querySelector('output').textContent)
            const a=samples[0][1],b=samples.at(-1)[1]
            if(a.length!==1792*1280*4||b.length!==a.length)throw Error('Wrong sample size')
            let changed=0
            for(let i=0;i<a.length;i++)if(a[i]!==b[i])changed++
            if(!changed)throw Error('Identical endpoints')
            for(const [progress,data] of samples.slice(1,-1)){
                for(let i=0;i<a.length;i++){
                    const value=Math.round((a[i]*(255-progress)+b[i]*progress)/255)
                    if(data[i]!==value)throw Error('Wrong blend at '+progress+' byte '+i+' actual '+data[i]+' expected '+value+' endpoints '+a[i]+' '+b[i])
                }
            }
            // Browser canvas readback can differ from the bytes handed to
            // putImageData. Report that separately from exact shader math.
            const canvasDeltas=samples.map(([progress,data,pixels])=>{
                let count=0,max=0
                for(let i=0;i<data.length;i++){
                    const delta=Math.abs(data[i]-pixels[i])
                    if(delta){count++;max=Math.max(max,delta)}
                }
                return {progress,count,max}
            })
            return {times,expected,changed,checked:a.length*(samples.length-2),canvasDeltas}
        }
        throw Error('Did not settle')
    }finally{frame.remove()}
}
