// Emit a Slab browser probe. The Wasm producer sends one shared orbit
// per grid. Host-side interval checks use the exact original camera too.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {join} from 'node:path'
import {retryBinding} from './retry.mjs'
import {completion} from './reply.mjs'
import {wordBinding} from '../../webidl-catalog/word-binding.mjs'
import {home,component,round,escape} from './home-oracle.mjs'
const [dir,size='8',mode]=process.argv.slice(2)
const side=Number(size)
assert.ok(!mode||mode==='preview'||mode==='slice'||(['scale','depth','cadence','compare'].includes(mode)&&side===2048))
assert.ok(Number.isInteger(side)&&side>0&&(side<=64||side===2048)&&(side&(side-1))===0)
const {budget,re,im,zoom,zoomBits}=await home(dir)
const view=[side,budget,zoomBits,...component(round(re)),...component(round(im))]
const ranges=side===2048?[[0,8],[side*side/2-4,8],[side*side-8,8]]:[[0,side*side]]
const samples=ranges.map(([first,length])=>{
    const expected=[],phases=[]
    for(let i=first;i<first+length;i++){
        const x=i%side,y=Math.floor(i/side)
        const dx=BigInt(2*x+1-side)*zoom/BigInt(side),dy=BigInt(side-2*y-1)*zoom/BigInt(side)
        const detail={}
        const actual=escape(re+dx,im+dy,budget,detail)
        phases.push(detail.phase??0)
        assert.notEqual(actual,null)
        assert.equal(escape(round(re)+dx,round(im)+dy,budget),actual)
        expected.push(actual)
    }
    return {first,length,expected,phases}
})
const local=name=>readFileSync(new URL(name,import.meta.url),'utf8')
const wasm=readFileSync(join(dir,'perturb_reference.wasm'))
const manifest=JSON.parse(readFileSync(join(dir,'perturb_reference.manifest.json')))
const code=readFileSync(join(dir,['preview','compare'].includes(mode)?'explorer_preview.wgsl':['slice','cadence'].includes(mode)?'explorer_slice.wgsl':'explorer_pixels.wgsl'),'utf8')
console.log(`async()=>{
${local('../../shapes-const-probe/compact/gpu-host.js')}
${wordBinding(wasm,manifest,'explorer_frame',completion)}
${retryBinding(manifest)}
${local('frame.js')}
const view=${JSON.stringify(view)},samples=${JSON.stringify(samples)}
const start=performance.now()
const binary=Uint8Array.from(atob('${wasm.toString('base64')}'),c=>c.charCodeAt(0))
const orbit=await openOrbit(binary,${JSON.stringify(code)})
try{
    const ready=performance.now(),runs=[]
    if(${mode==='compare'}){
        const control=await openOrbit(binary,
            ${JSON.stringify(mode==='compare'?readFileSync(join(dir,'explorer_pixels.wgsl'),'utf8'):'')})
        try{
            for(const side of [64,128,256]){
                const request=view.slice()
                request[0]=side
                const fast=await orbit.previewGrid(request,1n,()=>1n,{limit:side*side})
                const exact=await control.explorer(request)
                let pending=0,unresolved=0,checked=0
                for(let i=0;i<side*side;i++){
                    if(fast.counts[i]===0xffffffff)pending++
                    if(exact.counts[i]===0xffffffff)unresolved++
                    else if(fast.counts[i]!==0xffffffff){
                        if(fast.counts[i]!==exact.counts[i])throw Error('mismatch '+side+' at '+i)
                        checked++
                    }
                }
                if(unresolved||pending>Math.floor(side*side/1000))throw Error('incomplete coverage '+side)
                const indices=[]
                const resolved=await orbit.resolvedPreview(request,1n,()=>1n,{limit:side*side,onRetry:i=>indices.push(i)})
                if(resolved.retries!==pending||indices.length!==pending||new Set(indices).size!==pending||
                    indices.some(i=>fast.counts[i]!==0xffffffff)||resolved.counts.some((x,i)=>x!==exact.counts[i]))
                    throw Error('incorrect sparse repair')
                let interruption
                if(indices.length){
                    const first=indices[0]
                    const single=await orbit.resolvedPreview(request,1n,()=>1n,{first,length:1})
                    if(single.counts[0]!==exact.counts[first]||single.retries!==1)throw Error('wrong retry origin')
                    let epoch=1n
                    try{
                        await orbit.resolvedPreview(request,epoch,()=>epoch,{first,length:1,onRetry:()=>epoch++})
                        throw Error('stale retry published')
                    }catch(e){if(e.message!=='Superseded')throw e}
                    const cancel=new AbortController()
                    let started
                    try{
                        await orbit.resolvedPreview(request,2n,()=>2n,{first,length:1,signal:cancel.signal,onRetry(){
                            started=performance.now()
                            setTimeout(()=>cancel.abort(),0)
                        }})
                        throw Error('in-flight retry published')
                    }catch(e){
                        if(e.message!=='Superseded'||!cancel.signal.aborted)throw e
                        interruption=performance.now()-started
                    }
                }
                const colourStart=performance.now()
                const {rgba}=await orbit.colourPreview(resolved.samples,1n,()=>1n)
                const colourMs=performance.now()-colourStart
                if(rgba.some(x=>x>>>24!==255))throw Error('incorrect alpha')
                const bins=new Set(rgba).size
                const warm=[]
                for(let j=0;j<3;j++){
                    const begin=performance.now()
                    let ticks=0,timer,again
                    try{
                        again=await orbit.resolvedPreview(request,1n,()=>1n,{limit:side*side,onRetry(){
                            timer??=setInterval(()=>ticks++,4)
                        }})
                    }finally{clearInterval(timer)}
                    const ms=performance.now()-begin
                    if(again.retries!==pending||again.counts.some((x,i)=>x!==exact.counts[i]))throw Error('unstable replay')
                    warm.push({ms,retryMs:again.retryMs,ticks})
                }
                runs.push({side,checked,pending,unresolved,fast:fast.dispatchMs,exact:exact.dispatchMs,windows:exact.windows,
                    indices,interruption,bins,colourMs,retryMs:resolved.retryMs,completeMs:resolved.buildMs+resolved.dispatchMs+resolved.retryMs,warm})
            }
        }finally{control.close()}
        return runs
    }
    if(${mode==='preview'}){
        for(const {first,length,expected,phases} of samples){
            for(const limit of [length,Math.ceil(length/3)]){
                const {counts,samples:packed,dispatchMs,buildMs}=await orbit.previewGrid(view,1n,()=>1n,{first,length,limit})
                const bad=expected.findIndex((x,i)=>counts[i]!==0xffffffff&&counts[i]!==x)
                if(bad!==-1)throw Error('wrong preview '+(first+bad)+' got '+counts[bad]+' expected '+expected[bad])
                const pending=counts.filter(x=>x===0xffffffff).length
                if(counts.length!==length||pending>Math.floor(length/1000))throw Error('incomplete preview '+pending)
                let phaseError=0
                for(let i=0;i<length;i++)if(packed[i]!==0xffffffff)
                    phaseError=Math.max(phaseError,Math.abs((packed[i]&65535)-phases[i]))
                if(phaseError>2)throw Error('incorrect escape phase '+phaseError)
                runs.push({first,length,limit,dispatchMs,buildMs,pending,phaseError})
            }
        }
        if(view[0]===2048){
            for(const side of [64,128,256]){
                const request=view.slice()
                request[0]=side
                const {counts,dispatchMs,buildMs}=await orbit.previewGrid(request,1n,()=>1n,{limit:side*side})
                runs.push({side,dispatchMs,buildMs,pending:counts.filter(x=>x===0xffffffff).length})
            }
        }
        return {vendor:orbit.vendor,architecture:orbit.architecture,view,setup:ready-start,runs}
    }
    if(${mode==='cadence'}){
        let baseline
        for(const slice of [1856,128,64,32,32,64,128,1856]){
            const times=[]
            let last=performance.now()
            const onSlice=()=>{
                const now=performance.now()
                times.push(now-last)
                last=now
            }
            const {counts,dispatchMs,buildMs}=await orbit.explorer(view,Infinity,1n,()=>1n,{length:4096,slice,onSlice})
            if(samples[0].expected.some((x,i)=>x!==counts[i])||times.length!==Math.ceil(view[1]/slice))
                throw Error('incorrect slice plan')
            baseline??=counts
            if(counts.some((x,i)=>x!==baseline[i]))throw Error('changed count')
            runs.push({slice,buildMs,dispatchMs,times,pending:counts.filter(x=>x===0xffffffff).length})
        }
        return runs
    }
    if(${mode==='slice'}){
        for(const {first,length,expected} of samples){
            for(const [cap,slice] of [[Infinity,1856],[Infinity,64],[64,64],[0,127],[63,64],[65,64]]){
                const times=[]
                let last=performance.now(),cursor=0
                const onSlice=(a,b)=>{
                    if(a!==cursor||b!==Math.min(a+slice,view[1]))throw Error('wrong checkpoint boundary')
                    cursor=b
                    const now=performance.now()
                    times.push(now-last)
                    last=now
                }
                const {counts,prefix,dispatchMs}=await orbit.explorer(view,cap,1n,()=>1n,{first,length,slice,onSlice})
                if(cursor!==view[1]||counts.length!==length||prefix!==Math.min(cap,1286))
                    throw Error('incomplete checkpoint sequence')
                const bad=expected.findIndex((x,i)=>counts[i]!==x)
                if(bad!==-1)throw Error('slice '+slice+' prefix '+prefix+' pixel '+(first+bad)+' got '+counts[bad]+' expected '+expected[bad])
                runs.push({first,length,prefix,slice,dispatchMs,times})
            }
        }
        let epoch=1n,acks=0
        try{
            await orbit.explorer(view,Infinity,epoch,()=>epoch,{limit:8,slice:64,onSlice:()=>{acks++;epoch++}})
            throw Error('published stale checkpoint')
        }catch(e){if(e.message!=='Superseded'||acks!==1)throw e}
        return {vendor:orbit.vendor,architecture:orbit.architecture,view,acks,setup:ready-start,runs}
    }
    if(${mode==='depth'}){
        const depths=[1,16,64,128,256,512,1024,1856]
        for(const steps of [...depths,...depths.reverse()]){
            const request=view.slice()
            request[1]=steps
            const {counts,dispatchMs,windows,prefix}=await orbit.explorer(request,Infinity,1n,()=>1n,{length:4096})
            if(windows!==1||samples[0].expected.some((x,i)=>(x<=steps?x:0)!==counts[i]))
                throw Error('depth mismatch')
            runs.push({steps,prefix,dispatchMs,pending:counts.filter(x=>x===0xffffffff).length})
        }
        return runs
    }
    if(${mode==='scale'}){
        for(const length of [64,1024,4096,16384]){
            const {counts,dispatchMs,windows}=await orbit.explorer(view,Infinity,1n,()=>1n,{length,limit:length})
            if(windows!==1||samples[0].expected.some((x,i)=>x!==counts[i]))throw Error('prefix mismatch')
            runs.push({length,dispatchMs,pending:counts.filter(x=>x===0xffffffff).length})
            if(dispatchMs>1200)break
        }
        return runs
    }
    let checked=0,escaped=0
    for(const {first,length,expected} of samples){
        checked+=length
        escaped+=expected.filter(Boolean).length
        for(const [cap,limit] of [[Infinity,length],[64,length],[0,length],[Infinity,Math.ceil(length/3)]]){
            const t=performance.now()
            const {counts,windows,prefix,buildMs,dispatchMs}=await orbit.explorer(view,cap,1n,()=>1n,{first,length,limit})
            if(counts.length!==length||windows!==Math.ceil(length/limit))throw Error('incorrect window count')
            let pending=0
            for(let i=0;i<expected.length;i++){
                if(counts[i]===0xffffffff)pending++
                else if(counts[i]!==expected[i])throw Error('pixel '+i+' got '+counts[i]+' expected '+expected[i])
            }
            if(pending)throw Error('unresolved home pixels '+pending)
            if(prefix!==Math.min(cap,1286))throw Error('unexpected reference extent '+prefix)
            runs.push({first,windows,prefix,pending,buildMs,dispatchMs,ms:performance.now()-t})
        }
    }
    let epoch=1n,acks=0
    try{
        await orbit.explorer(view,Infinity,epoch,()=>epoch,{limit:1,progress:()=>{acks++;epoch++}})
        throw Error('published stale result')
    }catch(e){if(e.message!=='Superseded'||acks!==1)throw e}
    return {vendor:orbit.vendor,architecture:orbit.architecture,view,escaped,acks,checked,setup:ready-start,runs,shader:'${createHash('sha256').update(code).digest('hex')}'}
}finally{orbit.close()}
}`)
