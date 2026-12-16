// Emit a hardware WebGPU comparison at the opening and deeper views.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {retryBinding} from './retry.mjs'
import {completion} from './reply.mjs'
import {wordBinding} from '../../webidl-catalog/word-binding.mjs'
import {home,component,round,escape,load} from './home-oracle.mjs'
const [dir]=process.argv.slice(2)
const {budget,re,im,zoom,zoomBits}=await home(dir)
const view=[128,budget,zoomBits,...component(round(re)),...component(round(im))]
const powers=[0,8,12,16,20,28]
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
        return [i,n]
    })
    return {power,request,checks}
})
const local=name=>readFileSync(new URL(name,import.meta.url),'utf8')
const wasm=readFileSync(join(dir,'perturb_reference.wasm'))
const manifest=JSON.parse(readFileSync(join(dir,'perturb_reference.manifest.json')))
const direct=readFileSync(join(dir,'explorer_preview.wgsl'),'utf8')
const code=readFileSync(join(dir,'explorer_opened.wgsl'),'utf8')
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
            report.runs.push({pixels,power,opening,skip:sample.skipped,retries:sample.retries,changed,delta,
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
