// Run on a secure WebGPU origin with the complete local preview HTML.
// The temporary frame is always removed, including after an assertion.
const checkPreview = async html=>{
 const frame=document.createElement('iframe')
 frame.style='position:fixed;inset:0;z-index:999999;width:900px;height:800px;background:white'
 frame.srcdoc=html; document.body.append(frame)
 try{
 const sleep=ms=>new Promise(resolve=>setTimeout(resolve,ms))
 for(let j=0;j<120;j++){await sleep(100);if(frame.contentDocument.querySelector('footer')||frame.contentDocument.querySelector('#status')?.textContent.startsWith('Unable')) break}
 const doc=frame.contentDocument, el=q=>doc.querySelector(q)
 if(!el('footer'))throw Error(el('#status')?.textContent||'no frame')
 const results=[]
 for(const w of [900,360]){
 frame.style.width=w+'px';await sleep(100)
 for(const opt of el('select').options){
 el('select').value=opt.value;el('select').dispatchEvent(new Event('change'))
 const expected=opt.value.includes('exposed')?(opt.value.startsWith('cached')?4:9):(opt.value.startsWith('cached')?3:8)
 if(doc.querySelectorAll('.pass').length!==expected)throw Error('passes '+el('#status').textContent)
 el('input').value=32767;el('input').dispatchEvent(new Event('change'))
 const buttons=()=>[...doc.querySelectorAll('nav button')]
 if(buttons().length!==16)throw Error('layers')
 buttons()[0].click()
 if(doc.querySelectorAll('.port:disabled').length!==2)throw Error('source')
 for(let j=0;j<15;j++)el('.ports:last-child button:last-child').click()
 if(el('[aria-current]').textContent!=='16'||doc.querySelectorAll('.port:disabled').length!==2)throw Error('sink')
 for(let j=0;j<15;j++)el('.ports:first-child button:last-child').click()
 if(el('[aria-current]').textContent!=='1'||el('input').value!=='32767')throw Error('reverse')
 if(doc.documentElement.scrollWidth>w)throw Error('horizontal overflow')
 results.push([w,opt.value,doc.documentElement.scrollWidth,el('footer').textContent])
 }
 }
 return results
 }finally{frame.remove()}
}

// Instrument only the disposable test frame. An injected lane fault, a
// stale schedule or a guard overwrite must stop before the next submit.
async function checkRefusal(html){
    const cases=[
        ['status','tile_out[tile_dest] = a;', 'atomicStore(&status.code, 50u); tile_out[tile_dest] = a;',2],
        ['guard','tile_out[tile_dest] = a;', 'if tile_dest == 0u { tile_out[65536u] = 0u; } tile_out[tile_dest] = a;',2],
        ['stale','const schedule=ready.value','const schedule=ready.value^1',1]
    ]
    const results=[]
    for(const [name,original,mutant,expected] of cases){
        const frame=document.createElement('iframe')
        try{
            if(!html.includes(original))throw Error('missing injection point')
            frame.srcdoc=html.replace(original,()=>mutant).replace('device.queue.submit(',
                'window.submits=(window.submits||0)+1; device.queue.submit(')
            document.body.append(frame)
            for(let t=0;t<100;t++){
                await new Promise(resolve=>setTimeout(resolve,50))
                if(frame.contentDocument.querySelector('#status')?.textContent.startsWith('Unable'))break
            }
            const doc=frame.contentDocument, reason=doc.querySelector('#status')?.textContent
            if(frame.contentWindow.submits!==expected || doc.querySelector('article').children.length ||
                !doc.querySelector('form').hidden || !reason.includes(name==='stale'?'Fe rejected':'GPU pass failed'))
                throw Error(name+' '+reason+' submits '+frame.contentWindow.submits)
            results.push([name,expected,reason])
        }finally{frame.remove()}
    }
    return results
}
