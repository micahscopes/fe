// Run from the same origin as the exported page. Synthetic pointer
// capture tests the scheduling path, not a device's input or frame rate.
async function checkPinch(path='/',width=390,height=844,density=1){
    const frame=document.createElement('iframe')
    const wait=ms=>new Promise(resolve=>setTimeout(resolve,ms))
    const html=await (await fetch(path)).text()
    frame.style='position:fixed;inset:0;border:0;z-index:99999;width:'+width+'px;height:'+height+'px'
    frame.srcdoc=html.replace('<script type="module">','<script type="module">'+
        'Object.defineProperty(window,"devicePixelRatio",{value:'+Number(density)+'});window.jobs=[];window.paints=[];')
        .replace('const result=await orbit.resolvedPreview',
            'jobs.push(performance.now());const result=await orbit.resolvedPreview')
        .replace('displayed=snapshot','paints.push([performance.now(),side,left]);displayed=snapshot')
    document.body.append(frame)
    try{
        const w=frame.contentWindow
        async function ready(previous){
            for(let i=0;i<1000;i++){
                await wait(50)
                if(w.paints?.length>previous&&w.paints.at(-1)[2]===1)return
            }
            throw Error(w.document.querySelector('output')?.textContent??'Missing frame')
        }
        await ready(0)
        const doc=w.document,box=doc.querySelector('article'),plane=doc.querySelector('.plane')
        const bounds=box.getBoundingClientRect()
        if(bounds.left>0||bounds.top>0||bounds.right<width||bounds.bottom<height||
            doc.body.scrollWidth>width)throw Error('Incomplete viewport coverage')
        box.setPointerCapture=()=>{}
        const send=(name,id,x)=>box.dispatchEvent(new w.PointerEvent(name,{
            pointerId:id,clientX:x,clientY:height/2,bubbles:true,button:0,
        }))
        const jobs=w.jobs.length,paints=w.paints.length,poses=new Set()
        send('pointerdown',1,100)
        send('pointerdown',2,230)
        for(let i=1;i<=30;i++){
            await wait(16)
            send('pointermove',2,230+4*i)
            poses.add(plane.style.transform)
        }
        const pose=plane.style.transform,release=w.performance.now()
        if(poses.size!==30||w.jobs.length!==jobs)throw Error('Dropped input or premature render')
        send('pointerup',2,350)
        send('pointerup',1,100)
        if(!pose||plane.style.transform!==pose)throw Error('Release lost the contact pose')
        await ready(paints)
        if(plane.style.transform)throw Error('Placement survived the new frame')
        return {poses:poses.size,firstMs:w.paints[paints][0]-release,finalMs:w.paints.at(-1)[0]-release}
    }finally{frame.remove()}
}
