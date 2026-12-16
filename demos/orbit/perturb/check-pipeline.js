// Compare two interpretations of the same Fe plan. The serial control
// declines all overlap permissions. The clock covers the first sample
// request through the last canvas write and excludes pipeline compilation.
async function checkPipeline(path='/',density=3,serial=false){
    const frame=document.createElement('iframe')
    const wait=ms=>new Promise(resolve=>setTimeout(resolve,ms))
    let html=await (await fetch(path)).text()
    function inject(site,replacement){
        if(html.split(site).length!==2)throw Error('Missing probe site '+site)
        html=html.replace(site,()=>replacement)
    }
    inject('<script type="module">','<script type="module">'+
        'Object.defineProperty(window,"devicePixelRatio",{value:'+Number(density)+'});window.costs=[];')
    if(serial)inject('length,overlap,','length,overlap:false,')
    inject('const {rgba}=await orbit.colourPreview','const colourStart=performance.now();const {rgba}=await orbit.colourPreview')
    inject('if(!left){',`
        const paintStart=performance.now()
        const cost={length,dispatchMs:value.dispatchMs,retries:value.retries,retryMs:value.retryMs,
            colourMs:paintStart-colourStart,paintMs:0}
        costs.push(cost)
        if(!left){`)
    inject('displayed=snapshot','cost.paintMs=performance.now()-paintStart;displayed=snapshot')
    frame.style='position:fixed;inset:0;z-index:99999;border:0;width:390px;height:844px'
    frame.srcdoc=html
    document.body.append(frame)
    try{
        const w=frame.contentWindow
        for(let i=0;i<1200;i++){
            await wait(50)
            const doc=w.document,canvas=doc.querySelector('canvas')
            if(canvas?.dataset.remaining!=='1')continue
            const pixels=canvas.getContext('2d').getImageData(0,0,canvas.width,canvas.height).data
            const hash=await crypto.subtle.digest('SHA-256',pixels)
            const totals={}
            for(const row of w.costs)for(const [k,v] of Object.entries(row))totals[k]=(totals[k]??0)+v
            return {serial,status:doc.querySelector('output').textContent,passes:w.costs.length,totals,
                sha256:Array.from(new Uint8Array(hash),n=>n.toString(16).padStart(2,'0')).join('')}
        }
        throw Error(w.document.querySelector('output')?.textContent??'No frame')
    }finally{frame.remove()}
}
