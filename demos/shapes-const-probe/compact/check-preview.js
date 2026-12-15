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
