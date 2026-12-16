// Run a full frame and interrupt the next one at a known in-flight band.
// Record calls to the real host transport and keep the displayed pixels intact.
async function checkEpochs(html) {
    const frame=document.createElement('iframe')
    frame.style='position:fixed;inset:0;width:1320px;height:980px;z-index:999999'
    const inject=(key,replacement)=>{
        if(html.split(key).length!==2)throw Error('Missing probe site '+key)
        html=html.replace(key,()=>replacement)
    }
    inject('const stack=[initial]', 'window.record={bands:[],paint:[]};const stack=[initial]')
    inject('const band=orbit.band', 'const start=performance.now();const band=orbit.band')
    inject('const pixels=new Uint8ClampedArray',`
        record.bands.push([Number(token),y,result.height,performance.now()-start])
        const pixels=new Uint8ClampedArray`)
    inject('ctx.drawImage(layer,0,0)', 'record.paint.push([Number(token),width]);ctx.drawImage(layer,0,0)')
    inject('await host.GPUBuffer_mapAsync(read,GPUMapMode.READ)',`
        if(record.interrupt && request[0]===1792 && record.bands.at(-1)?.[1]>=480){
            record.interrupt=false
            record.reset=performance.now()
            document.querySelector('#reset').click()
        }
        await host.GPUBuffer_mapAsync(read,GPUMapMode.READ)`)
    inject("output.textContent='Rendering…'",`
        if(record.reset)record.resumed??=performance.now()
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
        if(!rec.resumed||rec.paint.some(([token,width])=>token===2&&width===1792)||
           rec.paint.at(-1)[0]!==3)throw Error('Stale presentation or missing reset')
        return {digest,bands:rows.length,totalMs:rows.reduce((a,b)=>a+b,0),
            longestMs:Math.max(...rows),resumeMs:rec.resumed-rec.reset,paint:rec.paint}
    }finally{frame.remove()}
}
