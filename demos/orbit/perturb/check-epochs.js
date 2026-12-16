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
    if(interruptFade){
        inject('fade.finished.then(()=>old.remove(),()=>old.remove())', `
            fade.finished.then(()=>old.remove(),()=>old.remove())
            if(window.record.interrupt){
                window.record.interrupt=false
                window.record.hit={duration:fade.effect.getTiming().duration}
                window.record.reset=performance.now()
                document.querySelector('#reset').click()
            }`)
    }else{
        inject('await host.GPUBuffer_mapAsync(read,mode,offset,length)',`
            const {width,y}=window.record.pending
            if(window.record.interrupt&&width===1792&&y<=520&&y+(length-8)/(4*width)>520){
                window.record.interrupt=false
                window.record.hit={width,y,length}
                window.record.reset=performance.now()
                document.querySelector('#reset').click()
            }
            await host.GPUBuffer_mapAsync(read,mode,offset,length)
            if(window.record.reset)window.record.mapped??=performance.now()`)
    }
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
        d().querySelector('.surface').dispatchEvent(new w.WheelEvent('wheel',{deltaY:-120,clientX:r.left+r.width/2,clientY:r.top+r.height/2,cancelable:true}))
        if(await ready()!==digest)throw Error('Reset changed pixels')
        if(!rec.hit||(!interruptFade&&!rec.mapped)||!rec.resumed||!rec.preview||
           rec.paint.some(([token,width])=>token===2&&width===1792)||rec.paint.at(-1)[0]!==3)
            throw Error('Stale presentation or missing reset '+JSON.stringify(rec.paint))
        const animations=d().querySelector('.plane').getAnimations({subtree:true})
        await Promise.all(animations.map(animation=>animation.finished))
        if(d().querySelector('canvas[aria-hidden]'))throw Error('Stale retained frame')
        return {digest,bands:rows.length,totalMs:rows.reduce((a,b)=>a+b,0),
            longestMs:Math.max(...rows),hit:rec.hit,mapMs:interruptFade?null:rec.mapped-rec.reset,
            previewMs:rec.preview-rec.reset,resumeMs:rec.resumed-rec.reset,paint:rec.paint}
    }finally{frame.remove()}
}
