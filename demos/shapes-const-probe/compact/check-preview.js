// Run on a secure WebGPU origin with the complete local preview HTML.
// The temporary frame is always removed, including after an assertion.
const checkPreview = async html=>{
    html=html.replace('const verifyAll=false','const verifyAll=true')
 const frame=document.createElement('iframe')
 frame.style='position:fixed;inset:0;z-index:999999;width:900px;height:800px;background:white'
 frame.srcdoc=html; document.body.append(frame)
 try{
 const sleep=ms=>new Promise(resolve=>setTimeout(resolve,ms))
 for(let j=0;j<120;j++){await sleep(100);if(frame.contentDocument.querySelector('footer')||frame.contentDocument.querySelector('#status')?.textContent.startsWith('Unable')) break}
 const doc=frame.contentDocument, el=q=>doc.querySelector(q)
 if(!el('footer'))throw Error(el('#status')?.textContent||'no frame')
 if(el('[aria-current]').textContent!=='9'||el('input').value!=='137')throw Error('initial cursor')
 const results=[]
 for(const w of [900,360]){
 frame.style.width=w+'px';await sleep(100)
 const requests=[...doc.querySelectorAll('fieldset button')]
 if(requests.length!==3)throw Error('reader controls')
 for(const request of [0,1,2,0]){
    const index=el('input').value
    requests[request].click()
    if(el('select').value!==(request?'groups@exposed':'prefix@exposed')||
       el('nav [aria-current]')?.textContent!=='1'||el('input').value!==index||
       doc.querySelectorAll('.pass').length!==(request?4:2)||
       el('fieldset [aria-pressed=true]')!==requests[request]||
       doc.documentElement.scrollWidth>w)throw Error('reader request '+request+' '+el('#status').textContent)
 }
 for(const opt of el('select').options){
 const productPanel=el('#product')
 const products=[...productPanel.querySelectorAll('tbody tr')]
 const prices=products.map(row=>Number(row.dataset.productNs))
 const winner=prices.indexOf(Math.min(...prices))
 if(productPanel.hidden||products.length!==4||prices.some(n=>!Number.isSafeInteger(n)||n<=0)||
    products.some((row,i)=>row.classList.contains('chosen')!==(i===winner)||
        row.cells[2].textContent!==Math.round(prices[i]/1000)+' µs'+(i===winner?' (chosen)':'')))
     throw Error('product choice')
 productPanel.open=true
 if(productPanel.scrollWidth>productPanel.clientWidth+1)throw Error('product overflow')
 const prior=[el('[aria-current]').textContent,el('input').value]
 el('select').value=opt.value;el('select').dispatchEvent(new Event('change'))
 if(el('fieldset [aria-pressed=true]'))throw Error('stale reader')
 if(el('[aria-current]').textContent!==prior[0]||el('input').value!==prior[1])throw Error('cursor moved')
 const saved=opt.value==='prefix@exposed'
 const axes=saved||opt.value==='axes@measured'
 const grid=axes||opt.value==='grid@measured'
 const grouped=opt.value.startsWith('groups@')
 const replay=opt.dataset.entry==='rtx_replay'
 if(replay && (!el('.note').textContent.includes('selected the bush') ||
    !el('#status').textContent.startsWith('2 + 7 + 7 layers')))throw Error('wrong replay')
 const tree=()=>[...doc.querySelectorAll('.tree button')]
 const leaves=[...doc.querySelectorAll('.tree span')]
 if(tree().length!==15||leaves.length!==16||leaves.some((x,i)=>Number(x.textContent)!==i+1))
     throw Error('incomplete factor tree')
 const original=Number(el('nav [aria-current]').textContent)
 for(let k=1;k<16;k++){
     const button=tree()[k-1]
     if(+button.dataset.event!==k||button.scrollWidth>button.clientWidth+1)throw Error('factor label')
     button.click()
     const selected=el('.tree [aria-pressed=true]')
     if(!selected||+selected.dataset.event!==k||Number(el('nav [aria-current]').textContent)!==k+1||
        el('input').value!==prior[1]||!!el('.estimate')!==grouped)
         throw Error('factor navigation '+opt.value+' '+k)
 }
 doc.querySelector('nav button').click()
 if(el('.tree [aria-pressed=true]')||el('.estimate')||!el('.split').textContent.includes('Both weights are one'))
     throw Error('initial action has no split')
 doc.querySelectorAll('nav button')[original-1].click()
 const panel=el('details')
 panel.open=true
 const row=el('tr[aria-current]')
 if(doc.querySelectorAll('article details tbody tr').length!==(saved?4:grid||replay?3:grouped?2:4)||
    !el('#status').textContent.startsWith(row.cells[axes?0:1].textContent+' layers'))throw Error('wrong comparison')
 const expected=grid?2:replay?3:opt.value.includes('exposed')?(grouped||opt.value.startsWith('cached')?4:9):(grouped||opt.value.startsWith('cached')?3:8)
 if(doc.querySelectorAll('.pass').length!==expected)throw Error('passes '+el('#status').textContent)
 const before=el('article').innerHTML
 el('input').value=32768;el('input').dispatchEvent(new Event('change'))
 const invalid=new Event('submit',{bubbles:true,cancelable:true})
 el('form').dispatchEvent(invalid)
 if(!invalid.defaultPrevented||before!==el('article').innerHTML)throw Error('invalid edit changed view')
 const modified=new frame.contentWindow.KeyboardEvent('keydown',{key:'Home',ctrlKey:true,bubbles:true,cancelable:true})
 el('nav [aria-current]').dispatchEvent(modified)
 if(modified.defaultPrevented||before!==el('article').innerHTML)throw Error('modified navigation')
 el('input').value=32767;el('input').dispatchEvent(new Event('change'))
 const buttons=()=>[...doc.querySelectorAll('nav button')]
 if(buttons().length!==16)throw Error('layers')
 for(const [key,layer] of [['Home',1],['ArrowLeft',1],['ArrowRight',2],['End',16],['ArrowRight',16],['ArrowLeft',15]]){
  const e=new frame.contentWindow.KeyboardEvent('keydown',{key,bubbles:true,cancelable:true})
  el('nav [aria-current]').dispatchEvent(e)
  if(!e.defaultPrevented||doc.activeElement!==buttons()[layer-1]||
    Number(el('nav [aria-current]').textContent)!==layer||el('input').value!=='32767')
    throw Error('key '+key)
 }
 const submit=new Event('submit',{bubbles:true,cancelable:true})
 el('form').dispatchEvent(submit)
 if(!submit.defaultPrevented)throw Error('form navigation')
 buttons()[0].click()
 if(doc.querySelectorAll('.port:disabled').length!==2)throw Error('source')
 const leading=row.cells[1].textContent.startsWith('2 + ')
 if(leading){
  const slots=[16383,32767,32766,32767]
  for(const j of [0,2,3,1]){
   el('.pairs button[data-event="'+(24+j)+'"]').click()
   const active=el('.pairs [aria-pressed=true]')
   if(!active||Number(active.dataset.event)!==24+j||Number(el('input').value)!==slots[j]||
      Number(el('nav [aria-current]').textContent)!==1+(j>>1)||
      !el('footer').textContent.includes('Invocation 16383')||
      !!active.querySelector('sup')!==(j===3))throw Error('register '+j)
   if(doc.documentElement.scrollWidth>w)throw Error('register overflow')
  }
 }
 buttons()[2].click()
 if(!!el('.registers')!==grid)throw Error('unexpected register schedule')
 if(leading){
  el('.inspect').click()
  if(doc.activeElement!==el('.pairs [aria-pressed=true]'))throw Error('register focus')
 }else if(el('.inspect'))throw Error('wrong kernel link')
 // Follow both operands to their physical writers and follow the
 // matching sum or difference back to this same logical butterfly.
 const widths=[...doc.querySelectorAll('.pass')].map(pass=>pass.children.length)
 let reads=0
 const setIndex=i=>{
  el('input').value=i
  el('input').dispatchEvent(new Event('change'))
 }
 for(const index of [0,137,32767]){
  setIndex(index)
  let layer=0
  for(const width of widths){
   for(let round=0;round<width;round++,layer++){
    buttons()[layer].click()
    if(!!el('.exchange')!==(width===7))throw Error('wrong exchange visibility')
    if(saved&&!layer&&[...doc.querySelectorAll('.saved strong')].map(x=>+x.textContent).join()!==[2*index,2*index+1].join())
        throw Error('wrong saved slots')
    if(widths.length===2){
     const p=+(layer>=widths[0]), r=round>>1, stride=4**r
     const size=2**width, cols=65536/size, lanes=size/4
     const tiles=1024/size
     // Reconstruct the high unprocessed row and low transformed
     // frequency directly from the natural-order butterfly index.
     const col=p?index%cols:Math.floor(index/2**round)%cols
     const row=p?Math.floor(index/cols):Math.floor(index/(cols*2**round))*2**round+index%2**round
     const lane=Math.floor(row/2**round)%(lanes/stride)*stride+row%stride
     const text=el('footer').textContent
     if(!text.includes('Workgroup '+Math.floor(col/tiles)+' · Lane '+(lane*tiles+col%tiles)+' · Column '+col))
        throw Error('wrong quartet placement '+layer+' '+index+' '+text)
     const lines=doc.querySelectorAll('.grid-map tbody tr')
     if(lines.length!==4)throw Error('missing register ports')
     for(let port=0;port<4;port++){
      const offset=lane+lanes*port, base=size*(col%tiles)
      const read=r?base+offset+((r-1)%2)*1024:cols*offset+col
      const write=r+1===width/2?(p?cols*offset+col:size*col+offset):
          base+(r%2)*1024+(lane-lane%stride)*4+lane%stride+port*stride
      if([...lines[port].cells].map(c=>+c.textContent).join()!==[port,read,write].join())
          throw Error('register route '+layer+' '+index+' '+port)
     }
    }
    if(width!==7)continue
    if(!el('.exchange p').textContent.startsWith('Round '+(round+1)+' of 7.'))throw Error('round')
    if(doc.documentElement.scrollWidth>w)throw Error('exchange overflow')
    for(const j of [0,1]){
     const button=doc.querySelectorAll('.reads button')[j]
     const slot=index+j*32768
     if(button.querySelector('small').textContent!=='Input '+slot)throw Error('wrong slot')
     if(!round){
      if(button.querySelector('b').textContent!=='Buffer slot '+slot)throw Error('buffer load')
      continue
     }
     const [,lane,kind,word]=button.textContent.match(/Lane (\d+) · (sum|difference)Shared word (\d+)$/)||[]
     const output=Math.floor(slot/2**(layer-1))%2
     if(kind!==(output?'difference':'sum'))throw Error('port order')
     button.click()
     const [,writer,tile,tiles]=el('footer').textContent.match(/Lane (\d+) · Tile (\d+) of (\d+)/)||[]
     if(writer!==lane||Number(word)!==(tile-1)*128+2*Math.floor(writer/tiles)+output)
      throw Error('writer mismatch')
     const back=doc.querySelectorAll('.ports:last-child button')[output]
     if(Number(back.querySelector('strong').textContent)!==slot)throw Error('wrong producer')
     back.click()
     if(Number(el('input').value)!==index||Number(el('nav [aria-current]').textContent)!==layer+1)
      throw Error('exchange round trip')
     reads++
    }
   }
  }
 }
 if(reads!==((replay||grouped||opt.value.startsWith('cached'))?72:0))throw Error('exchange count '+reads)
 buttons()[0].click()
 for(let j=0;j<15;j++)el('.ports:last-child button:last-child').click()
 if(el('[aria-current]').textContent!=='16'||doc.querySelectorAll('.port:disabled').length!==2)throw Error('sink')
 for(let j=0;j<15;j++)el('.ports:first-child button:last-child').click()
 if(el('[aria-current]').textContent!=='1'||el('input').value!=='32767')throw Error('reverse')
 if(!el('details').open)throw Error('lost comparison')
 if(doc.documentElement.scrollWidth>w)throw Error('horizontal overflow')
 results.push([w,opt.value,doc.documentElement.scrollWidth,el('footer').textContent,reads])
 }
 }
 return results
 }finally{frame.remove()}
}

// Instrument only the disposable test frame. An injected lane fault, a
// stale schedule or a guard overwrite must stop before the next submit.
async function checkRefusal(html){
    html=html.replace('const verifyAll=false','const verifyAll=true')
    const cases=[
        ['shader-ref','const sources=[assets','words[1]=3;const sources=[assets',0,'Invalid shader reference'],
        ['pipeline-duplicate','const sources=[assets','words[5]=0;const sources=[assets',0,'Invalid pipeline completion'],
        ['pipeline-missing','const sources=[assets','words.pop();const sources=[assets',0,'Incomplete pipeline batch'],
        ['pipeline-rejected','pipeline=await compile(sources[source])','if(slot===2)throw Error("compile rejected");pipeline=await compile(sources[source])',0,'compile rejected'],
        ['pending','profile_step(command,schedule,base,queueState,','profile_step(command,schedule,base,queueState|1,',0,'Fe rejected'],
        ['before-base','profile_step(command,schedule,base,queueState,','profile_step(command,schedule,base+2,queueState,',0,'Fe rejected'],
        ['reply','queue_resolve(state,ticket,','queue_resolve(state,ticket-2,',1,'Stale map reply'],
        ['busy','queue_issue(queueState,cursor)','queue_issue(queueState|1,cursor)',0,'Invalid queue request'],
        ['rejection','await host.GPUBuffer_mapAsync(read,mode,offset,length)','await Promise.reject(Error("map rejected"))',1,'map rejected'],
        ['wrong-word','let cursor=0','words[6]=4;let cursor=0',0,'Invalid copy range'],
        ['copy','let cursor=0','words[6]=3;let cursor=0',0,'Invalid copy range'],
        ['alias','let cursor=0','words[5]=0;let cursor=0',0,'Invalid copy range'],
        ['omitted','const result=destination','words.pop();const result=destination',0,'Missing readback'],
        ['upload-address','const start=address>>>0','const start=0xfffffffc',1,'Invalid input range'],
        ['upload-align','const item=pendingInput','address|=1;const item=pendingInput',1,'Invalid input range'],
        ['upload-count','const item=pendingInput','count--;const item=pendingInput',1,'Invalid input range'],
        ['upload-identity','const item=pendingInput','vector++;const item=pendingInput',1,'Invalid input range'],
        ['upload-repeat','const item=pendingInput','pendingInput.data=[];const item=pendingInput',1,'Invalid input range'],
        ['upload-rejected','item.data=new Uint32Array(buffer,start,count).slice()','return 0',1,'Invalid input'],
        ['upload-missing','item.data=new Uint32Array(buffer,start,count).slice()','return 1',1,'Invalid input'],
        ['upload-role','writeBatch(words.slice(2),null)','words[6]=0;writeBatch(words.slice(2),null)',0,'Invalid upload record'],
        ['upload-duplicate','writeBatch(words.slice(2),null)','words.push(...words.slice(2,6));writeBatch(words.slice(2),null)',0,'Invalid upload record'],
        ['upload-incomplete','writeBatch(words.slice(2),null)','writeBatch(words.slice(2,6),null)',0,'Incomplete upload batch'],
        ['upload-range','writeBatch(words.slice(10),','words[11]=4;writeBatch(words.slice(10),',1,'Invalid upload record'],
        ['upload-vector','writeBatch(words.slice(10),','words[13]=2;writeBatch(words.slice(10),',1,'Invalid upload record'],
        ['group-alias','fe.bind_groups()','fe.bind_groups();words[5]=words[4]',0,'Invalid binding record'],
        ['group-role','fe.bind_groups()','fe.bind_groups();words[6]=1',0,'Wrong binding role'],
        ['group-duplicate','fe.bind_groups()','fe.bind_groups();words[7]=0',0,'Invalid binding record'],
        ['group-omitted','fe.bind_groups()','fe.bind_groups();words.splice(-7)',0,'Incomplete bindings'],
        ['size','const [slot,bytes,usage]','words[1]=0;const [slot,bytes,usage]',0,'Invalid allocation'],
        ['encoder-clear','const copies=publication','words[2]=1;const copies=publication',0,'Invalid encoder lifetime'],
        ['encoder-end','const copies=publication','words.pop();const copies=publication',0,'Invalid encoder lifetime'],
        ['encoder-order','const copies=publication','words[3]=8;const copies=publication',0,'Invalid encoder lifetime'],
        ['copy-payload','let cursor=0','words[11]=0;let cursor=0',0,'Invalid copy range'],
        ['duplicate','const slots=[group,flags[id]]','words.splice(-1,0,3,extent);const slots=[group,flags[id]]',0,'Invalid dispatch'],
        ['missing','const slots=[group,flags[id]]','words.splice(-3,2);const slots=[group,flags[id]]',0,'Unfinished pass'],
        ['slot','const slots=[group,flags[id]]','words[4]=1;const slots=[group,flags[id]]',0,'Invalid group'],
        // Setup and the leading private pair precede the first tile.
        ['status','tile_out[tile_dest] = a;', 'atomicStore(&status.code, 50u); tile_out[tile_dest] = a;',3],
        ['guard','tile_out[tile_dest] = a;', 'if tile_dest == 0u { tile_out[65536u] = 0u; } tile_out[tile_dest] = a;',3],
        // In serial mode the first seven profiles consume 109 submissions.
        // The grid setup and its two passes must reject a wrong output port.
        ['grid-route','] = digit3[1];','] = digit3[2];',112,'Output mismatch'],
        ['grid-status','var digit3: array<u32, 4>;', 'atomicStore(&failed[tile_index], 50u); var digit3: array<u32, 4>;',111],
        ['axis-swapped','assets.axis_first,assets.axis_second','assets.axis_second,assets.axis_first',118,'GPU pass failed'],
        ['axis-binding','else if(pipelines.length===3)fe.axis_groups()','else if(pipelines.length===3){fe.axis_groups();words[words.length-8]=3}',116,'binding'],
        ['saved-binding','else if(saved)fe.saved_groups()','else if(saved){fe.saved_groups();words[26]=4}',123,'binding'],
        ['saved-copy','let cursor=0','if(publication===4)words[10]=4;let cursor=0',124,'Invalid copy range'],
        ['saved-publication','const [vector,upload,start','if(words[9]===4)words[9]=1;const [vector,upload,start',124,'Malformed launch'],
        ['saved-slot','* 2u + 1u] = digit0[5];','* 2u + 1u] = digit0[5] + 1u;',125,'Output mismatch'],
        ['saved-guard','* 2u + 1u] = digit0[5];','* 2u + 1u] = digit0[5]; if lane == 0u && column == 0u { tile_snapshot[65536u] = 0u; }',125,'GPU pass failed'],
        ['product-price','assets.product.index)', 'assets.product.index+1)',130,'Stale product profile'],
        ['product-write','fe.product_uploads()', 'fe.product_uploads();words[7]=0',130,'Invalid upload record'],
        ['product-result','const checked=(product?', 'if(product)new Uint8Array(fe.memory.buffer,ptr,bytes)[0]^=1;const checked=(product?',131,'Output mismatch at slot 0'],
        ['stale','schedule=previous.value','schedule=previous.value^1',1]
    ]
    const results=[]
    for(const [name,original,mutant,expected,message] of cases){
        const frame=document.createElement('iframe')
        try{
            if(!html.includes(original))throw Error('missing injection point')
            frame.srcdoc=html.replace('const budget=3*1024*1024','const budget=1500000').replace(original,()=>mutant).replace('host.GPUQueue_submit(host.GPUDevice_get_queue(device),',
                'window.submits=(window.submits||0)+1; host.GPUQueue_submit(host.GPUDevice_get_queue(device),')
                .replace('host.GPUQueue_writeBuffer(host.GPUDevice_get_queue(device),buffer,offset,data)',
                    '{window.uploads=(window.uploads||0)+1;host.GPUQueue_writeBuffer(host.GPUDevice_get_queue(device),buffer,offset,data)}')
            document.body.append(frame)
            for(let t=0;t<100;t++){
                await new Promise(resolve=>setTimeout(resolve,50))
                if(frame.contentDocument.querySelector('#status')?.textContent.startsWith('Unable'))break
            }
            const doc=frame.contentDocument, reason=doc.querySelector('#status')?.textContent
            if((frame.contentWindow.submits??0)!==expected || doc.querySelector('article').children.length ||
                !doc.querySelector('form').hidden || !doc.querySelector('#product').hidden || !reason.includes(message??(name==='stale'?'Fe rejected':'GPU pass failed')))
                throw Error(name+' '+reason+' submits '+frame.contentWindow.submits)
            if(name.startsWith('upload-')&&(frame.contentWindow.uploads??0)!==2*expected)
                throw Error(name+' wrote a partial batch')
            results.push([name,expected,reason])
        }finally{frame.remove()}
    }
    return results
}

// Observe a disposable copy of the bundle at the WebGPU call boundary.
// Reconstruct launch fields from bindings and queue writes, independently
// of the words array passed back by the Wasm entry.
async function tracePreview(html) {
    html=html.replace('const verifyAll=false','const verifyAll=true')
    function inject(needle,replacement) {
        if (html.split(needle).length!==2) throw Error('missing or ambiguous trace point '+needle)
        html=html.replace(needle,()=>replacement)
    }
    inject('const bind=(pipeline,group,buffers)=>host.GPUDevice_createBindGroup(device,',
        `const bound=new WeakMap(), writes=new WeakMap()
        const write=host.GPUDevice_get_queue(device).writeBuffer.bind(host.GPUDevice_get_queue(device))
        const observe=(buffer,offset,data)=>{
            write(buffer,offset,data)
            if(data.length===1){
                if(!writes.has(buffer))writes.set(buffer,new Map())
                writes.get(buffer).set(offset,data[0])
            }
        }
        const track=desc=>{
            const group=host.GPUDevice_createBindGroup(device,desc)
            bound.set(group,desc.entries.map(e=>e.resource.buffer))
            return group
        }
        const bind=(pipeline,group,buffers)=>track(`)
    inject('host.GPUQueue_writeBuffer(host.GPUDevice_get_queue(device),buffer,offset,data)',
        '{sent.push([arena.indexOf(buffer),offset,data.byteLength,data.length===1?data[0]:null]);observe(buffer,offset,data)}')
    inject('let queueState=base','const sent=[];let queueState=base')
    inject('const slots=[group,flags[id]]',`
                const [inputSlot,outputSlot,tableSlot]=bound.get(group)
                const expectedWrites=[]
                if(product)expectedWrites.push([3,0,size,null],[2,0,size,null],[4,size,4,guard])
                else if(tableSlot===config)expectedWrites.push([1,0,4,(option.value.startsWith('groups@')||option.value==='grid@measured'||(option.value==='axes@measured'||option.value==='prefix@exposed'))?0xfffffff6:command],[2,0,4,guard])
                else{
                    const prior=trace.length%count
                    if(!prior)expectedWrites.push([arena.indexOf(inputSlot),0,size,null],[3,size,4,guard],[4,size,4,guard])
                    if(!prior&&saved)expectedWrites.push([6,size,4,guard])
                    const begin=prior?trace.slice(-prior).reduce((sum,row)=>sum+row[1],0):0
                    expectedWrites.push([2,0,4,begin])
                    if(id===0)expectedWrites.push([2,size+4,4,n/(64*extent)])
                }
                if(JSON.stringify(sent)!==JSON.stringify(expectedWrites))throw Error('queue write mismatch')
                sent.length=0
                const slots=[group,flags[id]]`)
    inject('const setup={}', 'const setup={}, traces={}, liveBuffers=new Set(), liveTickets=new Set();let peak=0')
    inject('const buffers=[first,second]',`for(const b of arena){
                if(liveBuffers.has(b))throw Error('shared mutable buffer')
                liveBuffers.add(b)
            }
            if(liveBuffers.size>13)throw Error('arena budget exceeded')
            const buffers=[first,second]`)
    inject('const flags=[handles.get(4),handles.get(5),handles.get(8)]',`const flags=[handles.get(4),handles.get(5),handles.get(8)]
            const expectedGroups=[[first,second,params],[second,first,params],
                [first,second,params],[second,first,params],[status],[status],[first,params,config]]
            if(pipelines.length===3)expectedGroups.push([second,first,params],[status])
            if(saved)expectedGroups[2].push(arena[6])
            expectedGroups.forEach((expected,key)=>{
                if(saved&&key===3||product&&key!==0&&key!==4)return
                const actual=bound.get(handles.get(key))
                if(actual.length!==expected.length||expected.some((buf,i)=>buf!==actual[i]))
                    throw Error('unexpected bind group '+key)
            })`)
    inject('for(const slot of words)host.GPUBuffer_destroy(arena[slot])',`for(const slot of words){
                if(!liveBuffers.delete(arena[slot]))throw Error('unknown or repeated release')
                host.GPUBuffer_destroy(arena[slot])
            }`)
    inject('let queueState=base',`const trace=product?[]:(traces[option.value]=[])
            let queueState=base`)
    inject('const pass=host.GPUCommandEncoder_beginComputePass(encoder)',`let used,groupsX
                const bindings=[]
                const pass=host.GPUCommandEncoder_beginComputePass(encoder)`)
    inject('host.GPUComputePassEncoder_setPipeline(pass,pipelines[slot])', `used=pipelines[slot]
                        host.GPUComputePassEncoder_setPipeline(pass,used)`)
    inject('host.GPUComputePassEncoder_setBindGroup(pass,index,slots[slot])',`bindings.push([index,slots[slot]])
                        host.GPUComputePassEncoder_setBindGroup(pass,index,slots[slot])`)
    inject('host.GPUComputePassEncoder_dispatchWorkgroups(pass,x)',`if(groupsX!==undefined||!used||bindings.length!==2||
                        bindings.some(([index,obj],i)=>index!==i||obj!==slots[i])) throw Error('bad bindings')
                        groupsX=x
                        host.GPUComputePassEncoder_dispatchWorkgroups(pass,groupsX)`)
    inject('const [status,config,params,first,second,read]=arena',`
            if(arena.some((buf,i)=>buf.size!==(product?[4,4,size,size,size+4,size+8]:[4,4,size+8,size+4,size+4,saved?size+12:size+8,size+4])[i]||
                buf.usage!==[140,136,140,140,140,9,140][i]))throw Error('unexpected GPU allocation')
            const [status,config,params,first,second,read]=arena`)
    inject('host.GPUCommandEncoder_copyBufferToBuffer(encoder,source,from,read,to,length)',`
                    if(publication===4&&to>=8&&source!==arena[6])throw Error("wrong snapshot buffer")
                    const expected=to===size+8?size:to===0?0:to===4?(result===params?0:size):(result===params?size+4:0)
                    if(from!==expected)throw Error('wrong source offset')
                    host.GPUCommandEncoder_copyBufferToBuffer(encoder,source,from,read,to,length)`)
    inject('return port.readback(read,ticket,',`
                if(liveTickets.has(ticket))throw Error('ticket collision')
                liveTickets.add(ticket)
                peak=Math.max(peak,liveTickets.size)
                if(mode!==GPUMapMode.READ||offset!==0||length!==(publication===4?12:8)+bytes||
                    read.mapState!=='unmapped')throw Error('bad map')
                const outcome=await port.readback(read,ticket,`)
    inject('                })\n            }\n            // Copy the stream',`                })
                liveTickets.delete(ticket)
                if(read.mapState!=='unmapped'||queueState!==ticket+1)throw Error('bad release')
                return outcome
            }
            // Copy the stream`)
    inject('item.data=port.browser_input(',`if(trace.length!==vector*count)throw Error('bad upload order')
                    item.data=port.browser_input(`)
    inject('return {fault,sentinel,value}',`
                    const [src,dst,table]=bound.get(group)
                    if (result!==dst || sentinel!==guard || fault!==0) throw Error('bad reply')
                    if(product){
                        if(groupsX!==2||publication!==3||bytes!==4160||used!==pipelines[0]||
                            src!==first||dst!==second||table!==params)throw Error('wrong product dispatch')
                    }else if(table===params){
                        if(vector!==Math.floor(trace.length/count))throw Error('wrong verification input')
                        const controls=writes.get(table)
                        const kernel=pipelines.indexOf(used)
                        const radix=kernel>0?0:controls.get(size+4)
                        if(bytes!==(publication?size:0))throw Error('wrong readback size')
                        const axisWidth=(option.value==='axes@measured'||option.value==='prefix@exposed')?
                            2*(sources[compiled.indexOf(used)].match(/digit\\d+ = \\w+_(?:round|snapshot)/g)||[]).length:0
                        trace.push([controls.get(0),axisWidth|| (kernel===1?(option.value==='grid@measured'?8:7):Math.log2(radix)),
                            kernel,groupsX,buffers.indexOf(src),buffers.indexOf(dst),radix,publication])
                    }else if(table!==config || writes.get(table).get(0)!==((option.value.startsWith('groups@')||option.value==='grid@measured'||(option.value==='axes@measured'||option.value==='prefix@exposed'))?0xfffffff6:command) ||
                              groupsX!==512 || used!==pipelines[0]) throw Error('bad setup')
                    return {fault,sentinel,value}`)
    inject('return {draw,setup}', 'if(peak!==width||liveTickets.size||liveBuffers.size)throw Error("bad overlap");window.completed={setup,traces};return {draw,setup}')
    const frame=document.createElement('iframe')
    try{
        frame.srcdoc=html
        document.body.append(frame)
        for(let t=0;t<240;t++){
            await new Promise(resolve=>setTimeout(resolve,50))
            const doc=frame.contentDocument
            if(frame.contentWindow.completed && doc.querySelector('footer')){
                const {setup,traces}=frame.contentWindow.completed
                const select=doc.querySelector('select')
                for(const [key,{steps}] of Object.entries(setup)){
                    select.value=key
                    select.dispatchEvent(new Event('change'))
                    for(const [start,width,,groups,src,dst,,publication] of traces[key].slice(0,steps.length)){
                        const action=['Keep on GPU','Save snapshot','Return result',null,'Save layer 1 separately'][publication]
                        const expected=groups+' workgroups · Buffer '+src+' → '+dst+' · '+action
                        for(let depth=start;depth<start+width;depth++){
                            doc.querySelectorAll('nav button')[depth].click()
                            if(!doc.querySelector('footer').textContent.endsWith(expected))
                                throw Error('Dispatch mismatch '+key+' layer '+(depth+1))
                        }
                    }
                }
                return frame.contentWindow.completed
            }
            const status=frame.contentDocument.querySelector('#status')?.textContent
            if(status?.startsWith('Unable'))throw Error(status)
        }
        throw Error('no completed run')
    }finally{frame.remove()}
}

// Hold the first two setup replies until both requests are in flight,
// then exchange their tickets. Neither may authorize another dispatch.
async function checkCrossed(html){
    html=html.replace('const verifyAll=false','const verifyAll=true')
    const frame=document.createElement('iframe')
    try{
        frame.srcdoc=html.replace('const setup={}',`const setup={};window.tickets=[]
            let release
            window.both=new Promise(r=>release=r)
            window.submits=0`)
            .replace('host.GPUQueue_submit(host.GPUDevice_get_queue(device),', 'window.submits++;host.GPUQueue_submit(host.GPUDevice_get_queue(device),')
            .replace('const submit=()=>{','tickets.push(ticket);if(tickets.length===2)release();const submit=()=>{')
            .replace('await host.GPUBuffer_mapAsync(read,mode,offset,length)','await host.GPUBuffer_mapAsync(read,mode,offset,length);await window.both')
            .replace('queue_resolve(state,ticket,','queue_resolve(state,window.tickets.find(t=>t!==ticket),')
            .replace('host.GPUDevice_destroy(device)', 'window.retired=true;host.GPUDevice_destroy(device)')
        document.body.append(frame)
        for(let t=0;t<200;t++){
            await new Promise(resolve=>setTimeout(resolve,50))
            const w=frame.contentWindow, doc=frame.contentDocument
            if(!w.retired)continue
            if(w.submits!==2||!doc.querySelector('#status').textContent.includes('Stale map reply')||
                !doc.querySelector('form').hidden||doc.querySelector('article').children.length)
                throw Error('unexpected crossed reply outcome '+w.submits+' '+doc.querySelector('#status').textContent)
            return w.submits
        }
        throw Error('crossed reply timeout')
    }finally{frame.remove()}
}

// Fresh device per sample. Exclude module compilation and page rendering.
async function timeWaves(html){
    html=html.replace('const verifyAll=false','const verifyAll=true')
    const results=[]
    for(const width of [1,2,2,1,1,2,2,1]){
        const frame=document.createElement('iframe')
        try{
            frame.srcdoc=html.replace('const budget=3*1024*1024','const budget='+width*1500000)
                .replace('const profiles=new Map()', 'const started=performance.now();const profiles=new Map()')
                .replace('return {draw,setup}', 'window.elapsed=performance.now()-started;return {draw,setup}')
            document.body.append(frame)
            for(let t=0;t<240&&!frame.contentWindow.elapsed;t++){
                await new Promise(resolve=>setTimeout(resolve,50))
            }
            if(!frame.contentWindow.elapsed)throw Error('missing sample')
            results.push([width,frame.contentWindow.elapsed])
        }finally{frame.remove()}
    }
    return results
}

// Let WebGPU compile normally but release replies in descending slot order.
// In the rejection case the last two successful requests must still retire.
async function checkCompilation(html){
    html=html.replace('const verifyAll=false','const verifyAll=true')
    const results=[]
    for(const reject of [false,true]){
        const frame=document.createElement('iframe')
        try{
            frame.srcdoc=html.replace('const compiled=[], requests=[]',`
                const waiting=[], order=window.order=[]
                let arrived=0
                async function gated(source,slot){
                    const pipeline=await compile(sources[source])
                    await new Promise(resolve=>{
                        waiting[slot]=resolve
                        if(++arrived===sources.length)waiting[sources.length-1]()
                    })
                    if(slot===2&&${reject})throw Error('ordered rejection')
                    return pipeline
                }
                const compiled=[], requests=[]`)
                .replace('pipeline=await compile(sources[source])\n            }finally',
                    'pipeline=await gated(source,slot)\n            }finally')
                .replace('pending=fe.pipeline_reply','order.push(slot);if(slot)waiting[slot-1]();pending=fe.pipeline_reply')
                .replace('host.GPUQueue_submit(host.GPUDevice_get_queue(device),', 'window.sent=true;host.GPUQueue_submit(host.GPUDevice_get_queue(device),')
                .replace('host.GPUDevice_destroy(device)', 'window.atDestroy=order.join();host.GPUDevice_destroy(device)')
            document.body.append(frame)
            for(let t=0;t<240;t++){
                await new Promise(resolve=>setTimeout(resolve,50))
                if(frame.contentWindow.atDestroy!==undefined)break
            }
            const w=frame.contentWindow, doc=frame.contentDocument
            if(w.atDestroy!=='15,14,13,12,11,10,9,8,7,6,5,4,3,2,1,0'||!!w.sent===reject||
                (reject?!doc.querySelector('#status').textContent.includes('ordered rejection'):!doc.querySelector('footer')))
                throw Error('pipeline retirement '+w.atDestroy+' '+doc.querySelector('#status').textContent)
            results.push([reject,w.atDestroy,!!w.sent])
        }finally{frame.remove()}
    }
    return results
}

// Exercise the device driver in disposable frames. Inject loss at a map
// boundary without destroying the desktop session's actual adapter.
async function checkDevice(html){
    html=html.replace('const verifyAll=false','const verifyAll=true')
    const cases=[
        ['no adapter','await host.GPU_requestAdapter(host.Navigator_get_gpu(navigator))','null','1',0,'No WebGPU adapter'],
        ['adapter rejection','await host.GPU_requestAdapter(host.Navigator_get_gpu(navigator))',
            'await Promise.reject(Error("unavailable"))','1',0,'unavailable'],
        ['missing device','await host.GPUAdapter_requestDevice(adapter)','null','12',0,'Invalid device reply'],
        ['denied','await host.GPUAdapter_requestDevice(adapter)','await Promise.reject(Error("denied"))','12',0,'denied'],
        ['scope','host.GPUDevice_pushErrorScope(device,\'validation\')','(()=>{throw Error("scope")})()','1236',0,'scope'],
        ['loss','host.GPUDevice_get_lost(device).then','window.lose=info=>{loss=Error("WebGPU device lost. "+info.message)};host.GPUDevice_get_lost(device).then',
            '123456',1,'WebGPU device lost. test'],
        ['validation','const error=await host.GPUDevice_popErrorScope(device)','await host.GPUDevice_popErrorScope(device);const error=Error("validation failed")',
            '123456',131,'validation failed'],
        ['cleanup','const error=await host.GPUDevice_popErrorScope(device)','await host.GPUDevice_popErrorScope(device);throw Error("cleanup")',
            '123456',0,'primary'],
        ['success','let released=false','let released=false','123456',131,'']
    ]
    const results=[]
    for(const [name,original,mutation,sequence,submits,message] of cases){
        const frame=document.createElement('iframe')
        try{
            if(!html.includes(original))throw Error('missing device injection '+name)
            let src=html.replace(original,()=>mutation)
                .replace('let adapter,device','window.ops="";window.replies=[];window.sent=0;window.releases=0;let adapter,device')
                .replace('state=fe.device_step(state,ok)','window.replies.push(ok);state=fe.device_step(state,ok)')
                .replace('switch(state&255)','window.ops+=String(state&255);switch(state&255)')
                .replace('host.GPUQueue_submit(host.GPUDevice_get_queue(device),', 'window.sent++;host.GPUQueue_submit(host.GPUDevice_get_queue(device),')
                .replaceAll('host.GPUDevice_destroy(device)', 'void (window.releases++,host.GPUDevice_destroy(device))')
                .replace('const budget=3*1024*1024','const budget=1500000')
            if(name==='loss')src=src.replace('await host.GPUBuffer_mapAsync(read,mode,offset,length)',
                'const mapping=host.GPUBuffer_mapAsync(read,mode,offset,length);window.lose({message:"test"});await mapping')
            if(name==='cleanup')src=src.replace('pipeline=await compile(sources[source])','throw Error("primary")')
            frame.srcdoc=src
            document.body.append(frame)
            const w=frame.contentWindow, doc=()=>frame.contentDocument
            for(let t=0;t<240;t++){
                await new Promise(resolve=>setTimeout(resolve,50))
                if(doc().querySelector('footer')||doc().querySelector('#status')?.textContent.startsWith('Unable'))break
            }
            const status=doc().querySelector('#status')?.textContent
            if(name==='no adapter'&&w.replies.join()!=='2')throw Error('null was not delivered')
            if(name==='adapter rejection'&&w.replies.join()!=='0')throw Error('rejection was not delivered')
            if(w.ops!==sequence||w.releases!==Number(sequence.endsWith('6'))||w.sent!==submits||
                (message?(!status.includes(message)||!doc().querySelector('form').hidden||
                    doc().querySelector('article').children.length):!doc().querySelector('footer')))
                throw Error([name,status,w.ops,w.releases,w.sent].join(' '))
            results.push([name,w.ops,w.releases,w.sent])
        }finally{frame.remove()}
    }
    return results
}

// Observe actual release calls after success and failed prefixes.
async function checkRelease(html) {
    html=html.replace('const verifyAll=false','const verifyAll=true')
    const results=[]
    for(const [name,count,needle,change] of [
        ['partial',3,'arena.push(host.GPUDevice_createBuffer','if(slot===3)throw Error("partial");arena.push(host.GPUDevice_createBuffer'],
        ['readback',6,'await host.GPUBuffer_mapAsync(read,mode,offset,length)','throw Error("readback")'],
        ['complete',67,'const jobs=[]','const jobs=[]']
    ]){
        const frame=document.createElement('iframe')
        try{
            if(!html.includes(needle))throw Error('missing injection '+name)
            frame.srcdoc=html.replace(needle,change)
                .replace('const budget=3*1024*1024','window.events=[];const budget=1500000')
                .replace('host.GPUBuffer_destroy(arena[slot])', '(window.events.push(slot),host.GPUBuffer_destroy(arena[slot]))')
            document.body.append(frame)
            for(let t=0;t<240;t++){
                await new Promise(resolve=>setTimeout(resolve,50))
                const doc=frame.contentDocument
                if(doc.querySelector('footer')||doc.querySelector('#status')?.textContent.startsWith('Unable'))break
            }
            const log=frame.contentWindow.events, doc=frame.contentDocument
            if(log?.length!==count||log.some((slot,i)=>slot!==(count===67&&i<61?(i<54?5-i%6:60-i):(count-i-1)%6))||
               (name==='complete'?!doc.querySelector('footer'):!doc.querySelector('#status').textContent.includes(name)))
                throw Error('release '+name+' '+log+' '+doc.querySelector('#status')?.textContent)
            results.push([name,log.length])
        }finally{frame.remove()}
    }
    return results
}

// Instrument only the generated wrappers in a disposable frame.
async function checkCatalogHost(html){
    html=html.replace('const verifyAll=false','const verifyAll=true')
    const instrumented=html.replace('const host={','window.hits={};const host={')
        .replace(/((?:GPU|Navigator)\w+):\((?:self,)?\.\.\.args\)=>\{/g,'$&window.hits.$1=(window.hits.$1||0)+1;')
    const frame=document.createElement('iframe')
    try {
        frame.srcdoc=instrumented
        document.body.append(frame)
        for(let i=0;i<240;i++){
            await new Promise(resolve=>setTimeout(resolve,50))
            const doc=frame.contentDocument
            if(doc.querySelector('footer'))break
            if(doc.querySelector('#status')?.textContent.startsWith('Unable'))
                throw Error(doc.querySelector('#status').textContent)
        }
        const hits=frame.contentWindow.hits
        if(!frame.contentDocument.querySelector('footer')||Object.keys(hits).length!==36||
           hits.GPUBufferDescriptor_make_size_usage!==67||hits.GPUComputePipelineDescriptor_make_layout_compute!==17||
           hits.Navigator_get_gpu!==1||hits.GPUDevice_get_lost!==1||
           hits.GPUBuffer_get_size!==636||!hits.GPUDevice_get_queue||
           hits.GPUQueue_submit!==131||hits.GPUComputePassEncoder_dispatchWorkgroups!==131||
           hits.GPUCommandEncoder_copyBufferToBuffer!==318||hits.GPUBuffer_destroy!==67||
           hits.GPUDevice_destroy!==1)throw Error('Incomplete generated host replay')
        return hits
    } finally {frame.remove()}
}

// Exercise the error-only getter using a separate disposable device.
// Do not disturb any device used by the surrounding page.
async function checkCatalogLoss(html) {
    html=html.replace('const verifyAll=false','const verifyAll=true')
    const frame=document.createElement('iframe')
    try {
        frame.srcdoc=html.replace('const assets=', 'window.testHost=host;const assets=')
            .replace(/(window\.testHost=host;)[\s\S]*?<\/script>/,'$1</script>')
        document.body.append(frame)
        const w=frame.contentWindow
        for(let i=0;i<100&&!w.testHost;i++)await new Promise(r=>setTimeout(r,20))
        const host=w.testHost
        const adapter=await host.GPU_requestAdapter(host.Navigator_get_gpu(w.navigator))
        const device=await host.GPUAdapter_requestDevice(adapter)
        const lost=host.GPUDevice_get_lost(device)
        host.GPUDevice_destroy(device)
        const info=await lost
        const message=host.GPUDeviceLostInfo_get_message(info)
        if(typeof message!=='string'||message!==info.message||info.reason!=='destroyed')
            throw Error('Incorrect loss getter')
        for(const [name,wrong] of [['GPUDeviceLostInfo_get_message',{message}],
            ['Navigator_get_gpu',{}],['GPUDevice_get_lost',adapter],
            ['GPUDevice_get_queue',adapter],['GPUBuffer_get_size',{size:64}]]){
            let rejected=false
            try {await host[name](wrong)} catch(e){rejected=e instanceof w.TypeError}
            if(!rejected)throw Error('Missing receiver check for '+name)
        }
        return {reason:info.reason,rejected:5}
    } finally {frame.remove()}
}

// Instrument disposable shader copies only. Invert insertion by division
// independently of the Fe bit operations. Swap the two valid addresses
// for one lane, then restore them before the real loads. Only the extra
// assertion can turn that mutation into a failed run.
async function checkExchange(html){
    html=html.replace('const verifyAll=false','const verifyAll=true')
    const anchor='if ports[2] >= 128u || ports[3] >= 128u {'
    const kernels=['table_round','win_round','active_private_round','active_visible_round']
    if(html.split(anchor).length!==kernels.length+1)throw Error('Expected all cooperative kernels')
    const observed=[]
    for(const target of ['none',...kernels]){
        let kernel=0
        const instrumented=html.replaceAll(anchor,(_,offset)=>{
            const name=html.slice(0,offset).split('ports = ').at(-1).split('(')[0]
            if(name!==kernels[kernel++])throw Error('Unexpected tile kernel')
            const swap=target===name?
                'if phase == 3u && lane == 27u { let tmp = ports[2]; ports[2] = ports[3]; ports[3] = tmp; } ':''
            const check=[0,1].map(j=>{
                const slot='(lane + '+(64*j)+'u)'
                return 'if ports['+(2+j)+'] != 2u * ('+slot+' / (2u * span) * span + '+slot+
                    ' % span) + ('+slot+' / span) % 2u { atomicStore(&status.code, 50u); } '
            }).join('')
            return 'let span = 1u << phase; '+swap+check+swap+anchor
        })
        try{
            await checkCatalogHost(instrumented)
            if(target!=='none')throw Error('Missed port swap in '+target)
            observed.push('all routes verified')
        }catch(error){
            if(target==='none'||!error.message.includes('GPU pass failed'))throw error
            observed.push(target+' swap rejected')
        }
    }
    return observed
}

// Time unmodified, already downloaded bundles to the first verified graph.
// The checked product must also be visible. Alternate pair order and
// discard round zero. The GPU driver may retain compiled pipelines.
async function timeBundles(before,after,rounds=12,profileInputs=false){
    if(profileInputs){
        const time=html=>{
            const start='const vector=item.value'
            const end='for(const {buffer,offset,data} of batch)'
            if(html.split(start).length!==2||html.split(end).length!==2)throw Error('Missing timing point')
            return html.replace(start,start+';window.inputStart=performance.now()')
                .replace(end,`if(window.inputStart!==undefined){
                    (window.inputs??=[]).push(performance.now()-window.inputStart)
                    window.inputStart=undefined
                }
                `+end)
        }
        before=time(before)
        after=time(after)
    }
    const samples=[]
    for(let round=0;round<=rounds;round++){
        for(const index of round%2?[1,0]:[0,1]){
            const frame=document.createElement('iframe')
            try{
                const start=performance.now()
                frame.srcdoc=index?after:before
                document.body.append(frame)
                for(;;){
                    const doc=frame.contentDocument
                    if(doc.querySelector('footer')&&doc.querySelector('#product')?.hidden===false){
                        const sample={index,round,ms:performance.now()-start}
                        if(profileInputs){
                            sample.inputs=frame.contentWindow.inputs
                            if(sample.inputs?.length!==3*doc.querySelectorAll("select option").length)throw Error('Incomplete input timings')
                        }
                        samples.push(sample)
                        break
                    }
                    const status=doc.querySelector('#status')?.textContent
                    if(status?.startsWith('Unable')||performance.now()-start>15000)
                        throw Error(status||'Missing verified graph')
                    await new Promise(resolve=>setTimeout(resolve,5))
                }
            }finally{frame.remove()}
        }
    }
    return samples
}

// Observe actual WebGPU calls in a disposable frame. Keep the shipped
// demand path enabled, including product verification on the first visit.
async function checkDemand(html){
    const frame=document.createElement('iframe')
    const wait=ms=>new Promise(r=>setTimeout(r,ms))
    frame.srcdoc=html.replace('<script type="module">',`<script>
    window.calls=[]
    for(const [type,name] of [[GPUDevice,'createShaderModule'],[GPUDevice,'createBuffer'],
        [GPUDevice,'createBindGroup'],[GPUQueue,'submit'],[GPUBuffer,'destroy'],[GPUDevice,'destroy']]){
        const action=type.prototype[name]
        type.prototype[name]=function(...args){
            calls.push([type.name+'.'+name,args[0]?.size??0])
            return action.apply(this,args)
        }
    }
    </script><script type="module">`)
    document.body.append(frame)
    try{
        const results=[]
        const doc=()=>frame.contentDocument
        const el=q=>doc().querySelector(q)
        const choose=i=>{
            const s=el('select')
            s.selectedIndex=i
            s.dispatchEvent(new Event('change'))
        }
        let offset=0
        async function verify(name,modules,slots,submits,buffers,bytes){
            for(let i=0;i<600;i++){
                await wait(25)
                const status=el('#status')?.textContent
                if(status?.startsWith('Unable'))throw Error(status)
                if(el('footer')&&el('select').value===name&&status.includes('65,536 outputs verified on 3 inputs'))break
                if(i===599)throw Error('Timeout '+name+' '+status)
            }
            const calls=frame.contentWindow.calls.slice(offset)
            offset+=calls.length
            const count=key=>calls.filter(([op])=>op===key).length
            const observed=[count('GPUDevice.createShaderModule'),count('GPUDevice.createBindGroup'),
                count('GPUQueue.submit'),count('GPUDevice.createBuffer'),calls.reduce((sum,[,n])=>sum+n,0)]
            if(observed.join()!==[modules,slots,submits,buffers,bytes].join()||
                count('GPUBuffer.destroy')!==buffers||count('GPUDevice.destroy')!==+(modules>0))
                throw Error(name+' resources '+observed)
            results.push([name,...observed])
        }
        const base=4*4*65536+32
        const ask=i=>doc().querySelectorAll('fieldset button')[i].click()
        await verify('axes@measured',4,8,8,12,base+16*1040+20)
        ask(0)
        await verify('prefix@exposed',3,6,7,7,base+4*65536+8)
        ask(1)
        await verify('groups@exposed',2,5,13,6,base)
        ask(2)
        await verify('groups@exposed',0,0,0,0,0)
        if(el('fieldset [aria-pressed=true]').dataset.event!=='2')throw Error('stale demand')
        // Supersede two unstarted requests within the same task.
        choose(2);choose(3);choose(7)
        await verify('b65536@measured',1,4,25,6,base)
        choose(2)
        await verify('grid@measured',2,5,7,6,base)
        choose(3)
        await verify('groups@measured',2,6,10,6,base)
        choose(5)
        await verify('cached@measured',2,6,10,6,base)
        choose(6)
        await verify('cached@exposed',2,5,13,6,base)
        choose(8)
        await verify('b65536@exposed',1,4,28,6,base)
        choose(9)
        await verify('rtx@replay',2,6,10,6,base)
        ask(0)
        await verify('prefix@exposed',0,0,0,0,0)
        return results
    }finally{frame.remove()}
}

// Neither a forged receipt nor an underfunded job may start compiling.
// A superseded job already on the device must drain without replacing a
// newer cached view, even when its compilation fails.
async function checkDemandFailure(html){
    const results=[]
    for(const test of ['word','space','group','superseded','device']){
        const frame=document.createElement('iframe')
        const wait=ms=>new Promise(r=>setTimeout(r,ms))
        try{
            let source=html.replace('async function execute(){',`async function execute(){
                if(selection.name==='prefix@exposed')window.attempt={compiled:0,sent:0,released:0}`)
                .replace('const shader=host.', 'if(window.attempt)attempt.compiled++;const shader=host.')
                .replace('host.GPUQueue_submit(host.GPUDevice_get_queue(device),',
                    'if(window.attempt)attempt.sent++;host.GPUQueue_submit(host.GPUDevice_get_queue(device),')
                .replace('host.GPUDevice_destroy(device)','if(window.attempt)attempt.released++;host.GPUDevice_destroy(device)')
            if(test==='word')source=source.replace('profile,command,schedule}', 'profile,command,schedule:schedule^1}')
            if(test==='space')source=source.replace('const budget=3*1024*1024','const budget=1310759')
            if(test==='group')source=source.replace('needed=fe.selected_groups(command)','needed=fe.selected_groups(command);if(saved)words[0]=3')
            if(test==='device')source=source.replace('schedule=previous.value','schedule=(previous.value^(saved?1:0))>>>0')
            if(test==='superseded')source=source.replace('pipeline=await compile(sources[source])',
                'if(window.attempt&&slot===13){await new Promise(done=>window.drain=done);throw Error("late error")}pipeline=await compile(sources[source])')
            frame.srcdoc=source
            document.body.append(frame)
            const w=frame.contentWindow,el=q=>frame.contentDocument.querySelector(q)
            for(let i=0;i<400&&!el('footer');i++)await wait(25)
            if(!el('footer'))throw Error('initial view '+el('#status')?.textContent)
            el('fieldset button').click()
            if(test==='word'){
                const message=el('#status').textContent
                if(w.attempt||el('footer')||!message.includes('Invalid selected schedule'))throw Error(message)
                results.push([test,0,0,0,message])
                continue
            }
            if(test==='superseded'){
                for(let i=0;i<400&&!w.drain;i++)await wait(25)
                const select=el('select')
                select.selectedIndex=0
                select.dispatchEvent(new Event('change'))
                w.drain()
            }
            for(let i=0;i<400&&!w.attempt?.released;i++)await wait(25)
            await wait(40)
            const {compiled,sent,released}=w.attempt
            const message=el('#status').textContent
            const reason={word:'Invalid selected schedule',space:'Invalid selected schedule',group:'Invalid binding',device:'Unexpected device schedule',superseded:'10 + 6 layers'}
            if(released!==1||compiled!==(test==='word'||test==='space'?0:test==='superseded'?2:3)||sent!==+(test==='device')||
               !!el('footer')!==(test==='superseded')||!message.includes(reason[test]))
                throw Error(test+' '+JSON.stringify(w.attempt)+' '+message)
            results.push([test,compiled,sent,released,message])
        }finally{frame.remove()}
    }
    return results
}

// Hold one real compilation across selections. If the last request wants
// the same schedule, share it. Otherwise drain it and run only the latest.
async function checkMenu(html){
    const results=[]
    for(const same of [true,false]){
        const frame=document.createElement('iframe')
        const wait=ms=>new Promise(r=>setTimeout(r,ms))
        frame.srcdoc=html.replace('async function execute(){',`async function execute(){
            (window.events??=[]).push('start '+selection.name)`)
            .replace('pipeline=await compile(sources[source])',`
                if(slot===13&&!window.drain)await new Promise(done=>window.drain=done)
                pipeline=await compile(sources[source])`)
            .replace('host.GPUDevice_destroy(device)',"window.events.push('end '+selection.name);host.GPUDevice_destroy(device)")
        document.body.append(frame)
        try{
            const w=frame.contentWindow,el=q=>frame.contentDocument.querySelector(q)
            for(let i=0;i<400&&!el('footer');i++)await wait(25)
            const ask=j=>frame.contentDocument.querySelectorAll('fieldset button')[j].click()
            ask(0)
            for(let i=0;i<400&&!w.drain;i++)await wait(25)
            if(!w.drain)throw Error('Missing gated compilation')
            ask(1);ask(same?0:2)
            await wait(50)
            if(w.events.length!==3||el('footer'))throw Error('Concurrent device or early graph')
            w.drain()
            for(let i=0;i<400&&!el('footer');i++)await wait(25)
            const profiles=['axes@measured','prefix@exposed']
            if(!same)profiles.push('groups@exposed')
            if(el('select').value!==profiles.at(-1)||el('nav [aria-current]')?.textContent!=='1'||
               !el('#status').textContent.includes('65,536 outputs verified on 3 inputs')||
               w.events.join()!==profiles.flatMap(name=>['start '+name,'end '+name]).join())
                throw Error(w.events.join()+' '+el('#status').textContent)
            results.push([same,...w.events])
        }finally{frame.remove()}
    }
    return results
}
