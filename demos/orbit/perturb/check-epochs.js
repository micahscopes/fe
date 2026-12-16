// Run a full frame and interrupt the next one at a known in-flight band.
// Record calls to the real host transport and keep the displayed pixels intact.
async function checkEpochs(html,interruptFade=false) {
    const frame=document.createElement('iframe')
    frame.style='position:fixed;inset:0;width:1320px;height:980px;z-index:999999'
    const inject=(key,replacement)=>{
        if(html.split(key).length!==2)throw Error('Missing probe site '+key)
        html=html.replace(key,()=>replacement)
    }
    inject('const stack=[initial]', 'window.record={bands:[],paint:[]};const stack=[initial]')
    inject('const band=orbit.band', 'window.record.pending={width,y};const start=performance.now();const band=orbit.band')
    inject('layer.set(result.colours,y*width)',`
        window.record.bands.push([Number(token),y,result.height,performance.now()-start])
        layer.set(result.colours,y*width)`)
    inject('ctx.putImageData(new ImageData(pixels,width,height),0,0)', 'if(token===3n)window.record.preview??=performance.now();window.record.paint.push([Number(token),width]);ctx.putImageData(new ImageData(pixels,width,height),0,0)')
    const target=interruptFade?'bytes===4*1792*1280+4':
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
        if(!rec.mapped||!rec.resumed||!rec.preview||rec.paint.some(([token,width])=>token===2&&width===1792)||
           rec.paint.at(-1)[0]!==3)throw Error('Stale presentation or missing reset')
        if(interruptFade){
            for(const id of [1,3]){
                const amounts=rec.progress.filter(([token])=>token===id).map(([,amount])=>amount)
                if(amounts[0]!==0||amounts.at(-1)!==255||amounts.some((x,i)=>i&&x<amounts[i-1]))
                    throw Error('Incomplete or reversed fade')
            }
        }
        return {digest,progress:rec.progress,bands:rows.length,totalMs:rows.reduce((a,b)=>a+b,0),
            longestMs:Math.max(...rows),hit:rec.hit,mapMs:rec.mapped-rec.reset,
            previewMs:rec.preview-rec.reset,resumeMs:rec.resumed-rec.reset,paint:rec.paint}
    }finally{frame.remove()}
}
