    const stack=[initial], contacts=new Map()
    const ctx=canvas.getContext('2d')
    const current=()=>stack.at(-1)
    let revision=0n, running=false, gesture=null, lastWheel=-Infinity
    const active=token=>camera.orbit_is_current(revision,token)
    const target=()=>Math.ceil(canvas.getBoundingClientRect().width*devicePixelRatio)
    async function render(view,token){
        const final=orbit.level(view,target())
        const label='2^'+(view[3]-8)+'× · '
        for(const level of final?[0,final]:[0]){
            const width=view[0]<<level, height=view[1]<<level
            const layer=document.createElement('canvas')
            layer.width=width
            layer.height=height
            const g=layer.getContext('2d')
            let preferred=height, capacity
            for(let y=0;y<height;){
                if(!active(token))return
                const band=orbit.band(view,level,y,preferred)
                capacity??=band[1]
                const started=performance.now()
                const result=await orbit.submit(band,token,y,()=>{
                    if(!active(token))throw Error('Superseded')
                })
                if(!camera.orbit_accept_band(revision,y,band[1],result.epoch,result.first,result.height)){
                    if(!active(token))return
                    throw Error('Unexpected band completion')
                }
                if(result.width!==width||result.colours.length!==width*result.height)
                    throw Error('Unexpected band extent')
                const elapsed=BigInt(Math.round((performance.now()-started)*1000))
                preferred=camera.orbit_gpu_rows(result.height,elapsed,capacity)
                const pixels=new Uint8ClampedArray(result.colours.buffer)
                g.putImageData(new ImageData(pixels,width,result.height),0,y)
                y+=result.height
                output.textContent=label+'Refining '+Math.round(100*y/height)+'%'
            }
            if(!active(token))return
            canvas.width=width
            canvas.height=height
            ctx.drawImage(layer,0,0)
            output.textContent=label+width+' × '+height+(level===final?'':' · Refining…')
        }
    }
    async function requestFrame(){
        revision=camera.orbit_next_epoch(revision)
        if(!revision)throw Error('Frame counter exhausted')
        back.disabled=reset.disabled=stack.length<2
        if(running)return
        running=true
        canvas.setAttribute('aria-busy','true')
        for(;;){
            const token=revision
            output.textContent='Rendering…'
            try{await render(current(),token)}
            catch(e){if(active(token))output.textContent=e.message}
            if(active(token))break
        }
        running=false
        canvas.setAttribute('aria-busy','false')
    }
    function change(view){
        if(view.every((v,i)=>v===current()[i]))return
        stack.push(view)
        requestFrame()
    }
    function index(x,y,r) {
        const [w,h]=current()
        const cell=(px,size,n)=>Math.max(0,Math.min(n-1,Math.floor(px*n/size)))
        return cell(y-r.top,r.height,h)*w+cell(x-r.left,r.width,w)
    }
    function contact(){
        const [a,b]=contacts.values()
        if(!b)return {x:a.clientX,y:a.clientY,span:0}
        return {x:(a.clientX+b.clientX)/2,y:(a.clientY+b.clientY)/2,
            span:Math.max(1,Math.hypot(a.clientX-b.clientX,a.clientY-b.clientY))}
    }
    canvas.onpointerdown=e=>{
        if(e.button!==0||contacts.size>=2)return
        canvas.setPointerCapture(e.pointerId)
        contacts.set(e.pointerId,e)
        gesture={...contact(),rect:canvas.getBoundingClientRect()}
    }
    canvas.onpointermove=e=>{
        if(!contacts.has(e.pointerId))return
        contacts.set(e.pointerId,e)
        const p=contact(),g=gesture
        const scale=g.span?p.span/g.span:1
        canvas.style.transformOrigin=(g.x-g.rect.left)+'px '+(g.y-g.rect.top)+'px'
        canvas.style.transform='translate('+(p.x-g.x)+'px,'+(p.y-g.y)+'px) scale('+scale+')'
    }
    function finish(e){
        if(!contacts.has(e.pointerId))return
        contacts.set(e.pointerId,e)
        const p=contact(),g=gesture
        contacts.clear()
        canvas.style.transform=''
        if(e.type!=='pointerup')return
        const from=index(g.x,g.y,g.rect)
        if(!g.span&&Math.hypot(p.x-g.x,p.y-g.y)<5){
            change(orbit.focus(current(),from))
        }else{
            const step=g.span?Math.round(Math.log2(p.span/g.span)):0
            change(orbit.move(current(),from,index(p.x,p.y,g.rect),step))
        }
    }
    canvas.onpointerup=canvas.onpointercancel=canvas.onlostpointercapture=finish
    canvas.addEventListener('wheel',e=>{
        e.preventDefault()
        if(contacts.size||!e.deltaY||e.timeStamp-lastWheel<140)return
        lastWheel=e.timeStamp
        const i=index(e.clientX,e.clientY,canvas.getBoundingClientRect())
        change(orbit.move(current(),i,i,e.deltaY<0?1:-1))
    },{passive:false})
    back.onclick=()=>{if(stack.length>1)stack.pop();requestFrame()}
    reset.onclick=()=>{stack.length=1;requestFrame()}
    let lastLevel=orbit.level(current(),target())
    const resize=new ResizeObserver(()=>{
        const level=orbit.level(current(),target())
        if(level!==lastLevel){lastLevel=level;requestFrame()}
    })
    resize.observe(canvas)
