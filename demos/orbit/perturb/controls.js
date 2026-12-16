    const stack=[initial]
    const ctx=canvas.getContext('2d')
    const current=()=>stack.at(-1)
    let revision=0n, running=false, closed=false
    const active=token=>camera.orbit_is_current(revision,token)
    // CSS transforms preview gestures. They must never change the render grid.
    const target=()=>Math.ceil(parseFloat(getComputedStyle(canvas).width)*devicePixelRatio)
    let lastLevel=orbit.level(current(),target())
    async function render(view,token){
        const final=orbit.level(view,target())
        lastLevel=final
        const label='2^'+(view[3]-8)+'× · '
        const transition=orbit.transition(token,()=>revision)
        try {
            for(const level of final?[0,final]:[0]){
                const width=view[0]<<level, height=view[1]<<level
                const layer=new Uint32Array(width*height)
                function paint(data){
                    if(canvas.width!==width||canvas.height!==height){
                        canvas.width=width
                        canvas.height=height
                    }
                    const pixels=new Uint8ClampedArray(data.buffer,data.byteOffset,data.byteLength)
                    ctx.putImageData(new ImageData(pixels,width,height),0,0)
                }
                let preferred=height, capacity
                for(let y=0;y<height;){
                    if(!active(token))return
                    const band=orbit.band(view,level,y,preferred)
                    capacity??=band[1]
                    const started=performance.now()
                    const result=await orbit.submit(band,token,y,()=>{
                        if(!active(token))throw Error('Superseded')
                    },()=>revision)
                    if(!camera.orbit_accept_band(revision,y,band[1],result.epoch,result.first,result.height)){
                        if(!active(token))return
                        throw Error('Unexpected band completion')
                    }
                    if(result.width!==width||result.colours.length!==width*result.height)
                        throw Error('Unexpected band extent')
                    const elapsed=BigInt(Math.round((performance.now()-started)*1000))
                    preferred=camera.orbit_gpu_rows(result.height,elapsed,capacity)
                    layer.set(result.colours,y*width)
                    y+=result.height
                    output.textContent=label+'Refining '+Math.round(100*y/height)+'%'
                }
                if(!active(token))return
                if(!final)paint(layer)
                else if(!level){
                    const soft=await transition.blur(width,height,layer)
                    if(!active(token))return
                    paint(soft)
                }else if(matchMedia('(prefers-reduced-motion: reduce)').matches){
                    paint(layer)
                }else{
                    const blend=transition.settle(width,height,layer)
                    const next=clock.sequence(token)
                    for(;;){
                        const tick=await next()
                        if(!tick||!active(token))return
                        const {time,progress}=tick
                        const preview=progress===255?0n:token
                        const {ticket,data}=await blend({epoch:token,preview,time,progress})
                        if(!camera.orbit_accept_presentation(revision,true,token,preview,time,progress,
                            ticket.epoch,ticket.preview,ticket.time,ticket.progress)){
                            if(!active(token))return
                            throw Error('Unexpected presentation')
                        }
                        paint(data)
                        if(progress===255)break
                    }
                }
                output.textContent=label+width+' × '+height+(level===final?'':' · Refining…')
            }
        } finally { transition.close() }
    }
    async function requestFrame(){
        if(closed)return
        revision=camera.orbit_next_epoch(revision)
        clock.sync()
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
            if(closed||active(token))break
        }
        running=false
        canvas.setAttribute('aria-busy','false')
    }
    function change(view){
        if(view.every((v,i)=>v===current()[i]))return
        stack.push(view)
        requestFrame()
    }
    const unsubscribe=subscribeInput(canvas,camera,clock.record,current,(tag,a,b,x,y,scale)=>{
        if(tag===2){
            const unit=2**20
            canvas.style.transformOrigin=(a/unit)+'px '+(b/unit)+'px'
            canvas.style.transform='translate('+(x/unit)+'px,'+(y/unit)+'px) scale('+(scale/unit)+')'
            return
        }
        canvas.style.transform=''
        if(tag===4)change(orbit.focus(current(),a))
        if(tag===5)change(orbit.move(current(),a,b,x))
    },inputWords)
    back.onclick=()=>{if(stack.length>1)stack.pop();requestFrame()}
    reset.onclick=()=>{stack.length=1;requestFrame()}
    const resize=new ResizeObserver(()=>{
        if(closed)return
        const level=orbit.level(current(),target())
        if(level!==lastLevel){lastLevel=level;requestFrame()}
    })
    resize.observe(canvas)

    function close(){
        if(closed)return
        closed=true
        revision=0n
        unsubscribe()
        resize.disconnect()
        try{clock.sync()}finally{orbit.close()}
    }
