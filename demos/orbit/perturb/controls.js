    const ctx=canvas.getContext('2d')
    // Gesture input is relative to a stable viewport, even while the
    // last completed image has a pending camera transform.
    const plane=canvas.parentElement??canvas,surface=plane.parentElement??canvas
    let placement='',gesture=''
    const place=()=>{plane.style.transform=[gesture,placement].filter(Boolean).join(' ')}
    function replaceFrame(duration){
        if(canvas.ownerDocument&&canvas.dataset.ready&&!matchMedia('(prefers-reduced-motion: reduce)').matches){
            const old=canvas.ownerDocument.createElement('canvas')
            old.width=canvas.width
            old.height=canvas.height
            old.getContext('2d').drawImage(canvas,0,0)
            old.style.transform=placement
            old.style.pointerEvents='none'
            old.setAttribute('aria-hidden','true')
            for(const layer of plane.querySelectorAll('canvas[aria-hidden]'))
                layer.style.transform=placement+' '+layer.style.transform
            // Background tabs can suspend the animation clock while jobs finish.
            while(plane.childElementCount>4)plane.lastElementChild.remove()
            plane.insertBefore(old,canvas.nextSibling)
            const fade=old.animate([{opacity:1},{opacity:0}],{duration,delay:duration===1600?200:0,easing:'ease-in-out',fill:'both'})
            fade.finished.then(()=>old.remove(),()=>old.remove())
        }
        placement=''
        place()
    }
    const nav={edit:0,wheel:1,pop:2,refresh:3,present:4,written:5}
    const pack=view=>Array.from({length:6},(_,i)=>BigInt(view[2*i])|(BigInt(view[2*i+1])<<32n))
    function addressView(){
        const field=new URLSearchParams(location.hash.slice(1)).get('orbit')
        if(!field||!/^v1\.[0-9a-f]{96}$/.test(field))return initial
        return field.slice(3).match(/.{8}/g).map(word=>parseInt(word,16))
    }
    let requested=addressView()
    const seed=view=>clock.record(15,()=>camera.orbit_history_seed(...pack(view)))
    let historyWords=seed(requested)
    if(!historyWords.length){
        requested=initial
        historyWords=seed(requested)
    }
    if(historyWords.length!==15)throw Error('Invalid camera history')
    const current=()=>requested
    function historyStep(operation,epoch,view,time=0n){
        let code
        const words=clock.record(15,()=>{
            code=camera.orbit_history_step(operation,epoch,time,...pack(view),...historyWords)
        })
        if(code===1&&operation!==nav.present&&words.length===15){
            historyWords=words
            return true
        }
        if(code===0&&!words.length)return false
        if(operation===nav.present&&(code===2||code===3)&&words.length===6){
            const selected=words.flatMap(word=>[Number(word&0xffffffffn),Number(BigInt.asUintN(64,word)>>32n)])
            return {view:selected,push:code===2}
        }
        throw Error('Invalid history reply')
    }
    function depth(){
        const value=history.state?.orbitDepth
        return Number.isSafeInteger(value)&&value>0?value:0
    }
    function buttons(){
        back.disabled=depth()===0
        reset.disabled=current().every((word,i)=>word===initial[i])
    }
    function writeHistory(epoch){
        const plan=historyStep(nav.present,epoch,initial)
        if(!plan)return
        const address=new URL(location.href)
        const fields=new URLSearchParams(address.hash.slice(1))
        fields.set('orbit','v1.'+plan.view.map(word=>word.toString(16).padStart(8,'0')).join(''))
        address.hash=fields.toString()
        const state={...history.state,orbitDepth:depth()+Number(plan.push)}
        if(plan.push)history.pushState(state,'',address)
        else history.replaceState(state,'',address)
        if(!historyStep(nav.written,epoch,initial))throw Error('Unacknowledged history write')
        buttons()
    }
    let revision=0n, running=false, closed=false
    const active=token=>camera.orbit_is_current(revision,token)
    // CSS transforms preview gestures. They must never change the render grid.
    const target=()=>Math.ceil(parseFloat(getComputedStyle(canvas).width)*devicePixelRatio)
    let lastLevel=orbit.level(current(),target())
    async function render(view,token){
        const final=orbit.level(view,target())
        lastLevel=final
        const label='2^'+(view[3]-8)+'× · '
        const prepare=async count=>{
            if(orbit.prepare)await orbit.prepare(count,(index,total,name)=>{
                if(active(token))output.textContent='Preparing '+name+' · '+index+'/'+total
            })
            return active(token)
        }
        if(orbit.prepare&&!await prepare(1))return
        for(let level=0;level<=final;level++){
            const width=view[0]<<level, height=view[1]<<level
            const layer=new Uint32Array(width*height)
            function paint(data){
                replaceFrame(level===final?1600:300)
                if(canvas.width!==width||canvas.height!==height){
                    canvas.width=width
                    canvas.height=height
                }
                const pixels=new Uint8ClampedArray(data.buffer,data.byteOffset,data.byteLength)
                ctx.putImageData(new ImageData(pixels,width,height),0,0)
                if(canvas.dataset)canvas.dataset.ready='true'
                canvas.style.backgroundImage=''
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
            // Publish only complete layers. Crossfading uses the
            // compositor, so there is no GPU readback per animation tick.
            paint(layer)
            if(canvas.animate&&level!==final&&!matchMedia('(prefers-reduced-motion: reduce)').matches){
                canvas.animate([{filter:'blur(1.6px)'},{filter:'blur(0px)'}],
                    {duration:900,easing:'ease-out'})
            }
            output.textContent=label+width+' × '+height+(level===final?'':' · Refining…')
        }
        writeHistory(token)
    }
    function nextRevision(){
        const epoch=BigInt.asUintN(64,camera.orbit_next_epoch(revision))
        if(!epoch)throw Error('Frame counter exhausted')
        return epoch
    }
    function requestFrame(){
        if(closed)return
        const epoch=nextRevision()
        if(historyStep(nav.refresh,epoch,initial))return renderLatest(epoch)
    }
    async function renderLatest(epoch){
        revision=epoch
        clock.sync()
        buttons()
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
    function change(view,time,from,to){
        if(closed)return
        const epoch=nextRevision()
        if(!historyStep(time===undefined?nav.edit:nav.wheel,epoch,view,time))return
        const [width,height,,exponent]=current()
        const scale=2**(view[3]-exponent)
        if(gesture){
            // Keep the exact contact pose until its replacement is ready.
            // The overview camera snaps only the requested render to its grid.
            placement=gesture+' '+placement
        }else if(from!==undefined){
            const left=scale*(from%width+0.5),top=scale*(Math.floor(from/width)+0.5)
            const x=(to===undefined?width/2:to%width+0.5)-left
            const y=(to===undefined?height/2:Math.floor(to/width)+0.5)-top
            placement='translate('+(100*x/width)+'%,'+(100*y/height)+'%) scale('+scale+') '+placement
        }else placement=''
        gesture=''
        place()
        requested=view
        return renderLatest(epoch)
    }
    const unsubscribe=subscribeInput(surface,camera,clock.record,current,(tag,a,b,x,y,scale)=>{
        if(tag===2){
            const unit=2**20,k=scale/unit
            gesture='translate('+((x+a*(1-k))/unit)+'px,'+((y+b*(1-k))/unit)+'px) scale('+k+')'
            place()
            return
        }
        if(tag===3){gesture='';place()}
        if(tag===4)change(orbit.focus(current(),a),undefined,a)
        if(tag===5)change(orbit.move(current(),a,b,x),undefined,a,b)
    },inputWords,(time,from,to,step)=>change(orbit.move(current(),from,to,step),time,from,to))
    function replay(){
        if(closed)return
        const epoch=nextRevision()
        let view=addressView()
        if(!historyStep(nav.pop,epoch,view)){
            view=initial
            if(!historyStep(nav.pop,epoch,view))throw Error('Invalid history replay')
        }
        unsubscribe.reset()
        gesture=placement=''
        place()
        requested=view
        renderLatest(epoch)
    }
    window.addEventListener('popstate',replay)
    back.onclick=()=>{if(!back.disabled)history.back()}
    reset.onclick=()=>change(initial)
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
        window.removeEventListener('popstate',replay)
        resize.disconnect()
        try{clock.sync()}finally{orbit.close()}
    }
