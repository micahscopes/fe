// Run in a secure browser context on the explorer origin. Only instrument
// a disposable frame. Keep all generated checks and the normal warmup.
async function timeAckPrefix(url='/explorer.html',reverse=false,rounds=24){
    const response=await fetch(url,{cache:'no-store'})
    if(!response.ok||!Number.isInteger(rounds)||rounds<2||rounds%2)throw Error('Invalid experiment')
    const bytes=await response.arrayBuffer()
    const sha256=Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes)),
        b=>b.toString(16).padStart(2,'0')).join('')
    let html=new TextDecoder().decode(bytes)
    function before(anchor,extra){
        if(html.split(anchor).length!==2)throw Error('Missing or ambiguous anchor '+anchor)
        html=html.replace(anchor,()=>extra+'\n'+anchor)
    }
    before('device=await host.GPUAdapter_requestDevice(adapter)',`
        window.probe={adapter:[adapter.info.vendor,adapter.info.architecture],samples:[]}`)
    before('const setup={}', 'let sample')
    before('const submit=()=>','const submitted=sample&&performance.now()')
    before('let fault=0xffffffff','if(sample)sample.maps.push(performance.now()-submitted)')
    before('if(publication){','const checkStart=sample&&performance.now()')
    before('verified=1','if(sample&&publication)sample.checks.push(performance.now()-checkStart)')
    before('item.data=port.browser_input(', 'const inputStart=sample&&performance.now()')
    before("if(words.length)throw Error('Invalid input.')",`
        if(sample)sample.inputs.push([vector,performance.now()-inputStart])`)
    before('previous=await launch(id,',`
        if(sample)sample.trace.push([start,width,id,extent,src,dst,radix,publish])`)
    // Reuse compiled pipelines, never mutable arenas or outstanding replies.
    // Begin before allocation. Stop after the final unmap and buffer release.
    before('if(assets.product){',`
        const pair=['groups@exposed','prefix@exposed'].map(key=>jobs.find(job=>job.option.value===key))
        if(pair.some(job=>!job))throw Error('Missing snapshot profiles')
        for(let round=0;round<=${rounds};round++){
            for(let pos=0;pos<2;pos++){
                const job=pair[(round+pos+${Number(reverse)})%2]
                const name=job.option.value
                sample={round,name,maps:[],checks:[],inputs:[],trace:[]}
                const begin=performance.now()
                await run(job)
                sample.ms=performance.now()-begin
                if(failed)throw failed
                sample.plan=setup[name]
                window.probe.samples.push(sample)
                sample=undefined
            }
        }`)
    const frame=document.createElement('iframe')
    try{
        frame.srcdoc=html
        document.body.append(frame)
        const start=performance.now()
        while(performance.now()-start<120000){
            await new Promise(resolve=>setTimeout(resolve,50))
            const doc=frame.contentDocument
            const status=doc.querySelector('#status')?.textContent
            if(status?.startsWith('Unable'))throw Error(status)
            if(doc.querySelector('footer')&&doc.querySelector('#product')?.hidden===false)
                return {sha256,reverse,rounds,...frame.contentWindow.probe}
        }
        throw Error('Timed out before verified graph')
    }finally{frame.remove()}
}
