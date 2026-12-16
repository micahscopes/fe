// Emit a Slab browser probe. The Wasm producer sends one shared orbit
// per grid. Host-side interval checks use the exact original camera too.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {join} from 'node:path'
import {completion} from './reply.mjs'
import {wordBinding} from '../../webidl-catalog/word-binding.mjs'
import {home,component,round,escape} from './home-oracle.mjs'
const [dir,size='8']=process.argv.slice(2)
const side=Number(size)
assert.ok(Number.isInteger(side)&&side>0&&side<=64&&(side&(side-1))===0)
const {budget,re,im,zoom,zoomBits}=await home(dir)
const view=[side,budget,zoomBits,...component(round(re)),...component(round(im))]
const expected=[]
for(let y=0;y<side;y++)for(let x=0;x<side;x++){
    const dx=BigInt(2*x+1-side)*zoom/BigInt(side),dy=BigInt(side-2*y-1)*zoom/BigInt(side)
    const actual=escape(re+dx,im+dy,budget)
    assert.notEqual(actual,null)
    assert.equal(escape(round(re)+dx,round(im)+dy,budget),actual)
    expected.push(actual)
}
const local=name=>readFileSync(new URL(name,import.meta.url),'utf8')
const wasm=readFileSync(join(dir,'perturb_reference.wasm'))
const manifest=JSON.parse(readFileSync(join(dir,'perturb_reference.manifest.json')))
const code=readFileSync(join(dir,'explorer_pixels.wgsl'),'utf8')
console.log(`async()=>{
${local('../../shapes-const-probe/compact/gpu-host.js')}
${wordBinding(wasm,manifest,'explorer_frame',completion)}
${local('frame.js')}
const view=${JSON.stringify(view)},expected=${JSON.stringify(expected)}
const start=performance.now()
const orbit=await openOrbit(Uint8Array.from(atob('${wasm.toString('base64')}'),c=>c.charCodeAt(0)),${JSON.stringify(code)})
try{
    const ready=performance.now(),runs=[]
    for(const cap of [Infinity,64,0,Infinity]){
        const t=performance.now()
        const {counts,prefix,buildMs,dispatchMs}=await orbit.explorer(view,cap)
        let pending=0
        for(let i=0;i<expected.length;i++){
            if(counts[i]===0xffffffff)pending++
            else if(counts[i]!==expected[i])throw Error('pixel '+i+' got '+counts[i]+' expected '+expected[i])
        }
        if(pending)throw Error('unresolved home pixels '+pending)
        if(prefix!==Math.min(cap,1286))throw Error('unexpected reference extent '+prefix)
        runs.push({prefix,pending,buildMs,dispatchMs,ms:performance.now()-t})
    }
    return {vendor:orbit.vendor,architecture:orbit.architecture,view,escaped:expected.filter(Boolean).length,
        checked:expected.length,setup:ready-start,runs,shader:'${createHash('sha256').update(code).digest('hex')}'}
}finally{orbit.close()}
}`)
