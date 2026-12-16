// Emit a hardware WebGPU comparison at the opening and deeper views.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {retryBinding} from './retry.mjs'
import {completion} from './reply.mjs'
import {wordBinding} from '../../webidl-catalog/word-binding.mjs'
import {home,component,round,escape,load} from './home-oracle.mjs'
const [dir,mode]=process.argv.slice(2)
const distance=mode==='--distance'
if(mode&&!distance)throw Error('Unknown probe mode')
// Central differences on two Q1024 orbits, independent of tangent arithmetic.
function estimate(a,b,n){
    const h=1n<<784n
    const real=x=>Number(x>>512n)*2**-512
    function orbit(delta){
        let x=0n,y=0n
        for(let k=0;k<n;k++)[x,y]=[((x*x-y*y)>>1024n)+a+delta,((x*y)>>1023n)+b]
        return [x,y]
    }
    const [x,y]=orbit(h),[u,v]=orbit(-h)
    const speed=Math.hypot(real(x-u),real(y-v))*2**239
    const r=Math.hypot(...orbit(0n).map(real))
    return 8-Math.log2(r*Math.log(r)/speed)
}
const {budget,re,im,zoom,zoomBits}=await home(dir)
const view=[128,budget,zoomBits,...component(round(re)),...component(round(im))]
const powers=[0,8,12,16,20,28,32,36]
const {api}=await load(dir,'orbit_camera')
const cases=powers.map(power=>{
    const request=view.slice()
    request[2]-=power*2**23
    request[1]=api.orbit_explorer_steps(request[2])
    const side=request[0],span=zoom>>BigInt(power)
    const delta=x=>round(BigInt(2*x+1-side)*span/BigInt(side))
    const indices=[0,1,side-1,side*(side-1),side*side-1,side*side/2+side/2,3019,7277]
    const checks=indices.map(i=>{
        const n=escape(round(re)+delta(i%side),round(im)-delta(Math.floor(i/side)),request[1])
        if(n===null)throw Error('Interval oracle undecided')
        const tone=distance&&n?estimate(round(re)+delta(i%side),round(im)-delta(Math.floor(i/side)),n):null
        return [i,n,tone]
    })
    return {power,request,checks}
})
const local=name=>readFileSync(new URL(name,import.meta.url),'utf8')
const wasm=readFileSync(join(dir,'perturb_reference.wasm'))
const manifest=JSON.parse(readFileSync(join(dir,'perturb_reference.manifest.json')))
const direct=readFileSync(join(dir,'explorer_preview.wgsl'),'utf8')
const code=readFileSync(join(dir,distance?'explorer_distance.wgsl':'explorer_opened.wgsl'),'utf8')
console.log(`async()=>{
${local('../../shapes-const-probe/compact/gpu-host.js')}
${wordBinding(wasm,manifest,'explorer_frame',completion)}
${retryBinding(manifest)}
${local('frame.js')}
const cases=${JSON.stringify(cases)}
const binary=Uint8Array.from(atob('${wasm.toString('base64')}'),c=>c.charCodeAt(0))
const start=performance.now()
const control=await openOrbit(binary,${JSON.stringify(direct)})
const ready=performance.now()
let orbit
const report={device:control.architecture,directSetup:ready-start,runs:[]}
try{
    orbit=await openOrbit(binary,${JSON.stringify(code)})
    report.openingSetup=performance.now()-ready
    for(const {power,request,checks} of cases){
        let ref,colours
        for(const opening of [false,true,true,false,false,true]){
            const t=performance.now()
            const renderer=opening?orbit:control
            const sample=await renderer.resolvedPreview(request,1n,()=>1n,{limit:65536,opening})
            const ms=performance.now()-t
            for(const [i,n] of checks)if(sample.counts[i]!==n)throw Error('Oracle mismatch '+power+' '+i)
            let worst=0,tones=0
            if(${distance}&&opening){
                for(const [i,n,tone] of checks){
                    if(!n)continue
                    const word=sample.samples[i]
                    if(!(word&0x40000000))throw Error('Missing distance '+power+' '+i)
                    const err=Math.abs((word&65535)/512-tone)
                    if(!Number.isFinite(err)||err>0.03)throw Error('Distance error '+power+' '+i+' '+err)
                    worst=Math.max(worst,err)
                    tones++
                }
            }
            ref??=sample
            let changed=0,delta=0
            for(let i=0;i<sample.samples.length;i++){
                if(sample.counts[i]!==ref.counts[i])throw Error('Count mismatch '+power+' '+i)
                if(sample.samples[i]!==ref.samples[i])changed++
                delta=Math.max(delta,Math.abs(sample.samples[i]-ref.samples[i]))
            }
            if(power>=12&&opening&&!sample.skipped)throw Error('Expected a skipped prefix')
            const {rgba}=await renderer.colourPreview(sample.samples.slice(),1n,()=>1n)
            colours??=rgba
            if(rgba.length!==sample.counts.length)throw Error('Invalid colour length')
            let pixels=0
            for(let i=0;i<rgba.length;i++)if(rgba[i]!==colours[i])pixels++
            report.runs.push({worst,tones,pixels,power,opening,skip:sample.skipped,retries:sample.retries,changed,delta:${distance}?null:delta,
                plan:sample.buildMs,gpuRead:sample.dispatchMs,ms})
        }
        const sparse=await orbit.resolvedPreview(request,1n,()=>1n,
            {opening:true,first:129,length:64,grid:[8,16]})
        for(let i=0;i<64;i++){
            const k=129+16*(i%8+Math.floor(i/8)*request[0])
            if(sparse.counts[i]!==ref.counts[k])throw Error('Sparse mismatch '+power+' '+i)
        }
    }
    return report
}finally{orbit?.close();control.close()}
}`)
