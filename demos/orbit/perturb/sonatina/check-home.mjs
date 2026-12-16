// Generate a browser replay of the portable Fe entry against the existing
// GPU pipeline. Check independent interval witnesses before emitting it.
import {readFileSync} from 'node:fs'
import {replay} from './replay.mjs'
import {join} from 'node:path'
import assert from 'node:assert/strict'
import {home,load,round,escape,component} from '../home-oracle.mjs'
const [dir,control]=process.argv.slice(2)
const {api}=await load(dir,'sona_orbit')
const {re,im,budget,zoom,zoomBits}=await home(control)
const request=[128,budget,zoomBits,...component(round(re)),...component(round(im))]
const distance=process.argv.includes('--distance')
const shared=process.argv.includes('--shared')
const entry=shared?(distance?'orbit_view_distance':'orbit_view'):distance?'orbit_distance':'orbit_home'
const args=shared?request:[]
const pixels=Uint32Array.from({length:128*128},(_,i)=>api[entry](i,...args))
if(shared){
    const fixed=distance?'orbit_distance':'orbit_home'
    pixels.forEach((word,i)=>assert.equal(word,api[fixed](i),'specialization at '+i))
}
const delta=x=>round(BigInt(2*x+1-128)*zoom/128n)
const indices=[0,1,127,16256,16383,8256,3019,7277,...Array.from({length:24},(_,i)=>(i*6761+173)%16384)]
for(const i of indices){
    const n=escape(round(re)+delta(i%128),round(im)-delta(i>>7),budget)
    assert.equal((pixels[i]>>>16)&0x3fff,n,'Interval witness '+i)
}
console.error('Wasm pixels',pixels.length,'interval witnesses',indices.length)
// Include a bad index after the full lattice so the checked map must
// report the error and also mask the remaining lanes of the final group.
const input=Uint32Array.from({length:pixels.length+1},(_,i)=>i)
const oracle=Array.from(pixels,x=>[0,x])
assert.throws(()=>api[entry](pixels.length,...args),/revert/)
oracle.push([1,0])
const portable=process.argv.includes('--sonatina')
const shader=replay(dir,entry,input,oracle,portable,shared?request:null)
if(portable){
    console.log(shader)
}else{
    const read=path=>readFileSync(new URL('../'+path,import.meta.url),'utf8')
    const {wordBinding}=await import('../../../webidl-catalog/word-binding.mjs')
    const {completion}=await import('../reply.mjs')
    const {retryBinding}=await import('../retry.mjs')
    const manifest=JSON.parse(readFileSync(join(control,'perturb_reference.manifest.json')))
    const wasm=readFileSync(join(control,'perturb_reference.wasm'))
    const wgsl=readFileSync(join(control,distance?'explorer_distance.wgsl':'explorer_preview.wgsl'),'utf8')
    console.log(`async()=>{
    ${read('../../shapes-const-probe/compact/gpu-host.js')}
    ${wordBinding(wasm,manifest,'explorer_frame',completion)}
    ${retryBinding(manifest)}
    ${read('frame.js')}
    const expected=${JSON.stringify([...pixels])}
    const binary=Uint8Array.from(atob('${wasm.toString('base64')}'),c=>c.charCodeAt(0))
    const renderer=await openOrbit(binary,${JSON.stringify(wgsl)})
    try{
        const {samples}=await renderer.previewGrid(${JSON.stringify(request)},1n,()=>1n,{limit:65536})
        if(samples.length!==expected.length)throw Error('Size mismatch')
        const i=samples.findIndex((x,i)=>x!==expected[i])
        if(i!==-1)throw Error('Packed word mismatch '+i)
        return {device:renderer.architecture,checked:samples.length}
    }finally{renderer.close()}
    }`)
}
