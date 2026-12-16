// Pipe the generated check-opening.mjs --distance probe through this
// instrumenter. Timestamp only the compute pass. Keep readback on the
// normal bridge and collect timestamps after it has completed.
import {readFileSync} from 'node:fs'
let s=readFileSync(0,'utf8')
function edit(a,b){
    if(s.split(a).length!==2)throw Error('Expected one '+a)
    s=s.replace(a,()=>b)
}
edit('const d = await host.GPUAdapter_requestDevice(adapter)',`
    const d=await adapter.requestDevice({requiredFeatures:['timestamp-query']})
    const querySet=d.createQuerySet({type:'timestamp',count:2})
    const resolve=d.createBuffer({size:16,usage:GPUBufferUsage.QUERY_RESOLVE|GPUBufferUsage.COPY_SRC})
    const stamps=d.createBuffer({size:16,usage:GPUBufferUsage.MAP_READ|GPUBufferUsage.COPY_DST})
    async function elapsed(){
        await stamps.mapAsync(GPUMapMode.READ)
        const [a,b]=new BigUint64Array(stamps.getMappedRange())
        stamps.unmap()
        if(b<=a)throw Error('Invalid timestamps')
        return Number(b-a)/1e6
    }`)
edit('host.GPUCommandEncoder_beginComputePass(enc)','enc.beginComputePass({timestampWrites:{querySet,beginningOfPassWriteIndex:0,endOfPassWriteIndex:1}})')
edit('record(enc)\n                host.GPUQueue_submit',`record(enc)
                enc.resolveQuerySet(querySet,0,2,resolve,0)
                enc.copyBufferToBuffer(resolve,0,stamps,0,16)
                host.GPUQueue_submit`)
edit('return {...(port.explorer_frame','return {elapsed,...(port.explorer_frame')
if(process.argv[2]==='--pair'){
    const [, , ,left,right,mode]=process.argv
    if(!['direct','opening'].includes(mode))throw Error('Specify direct or opening')
    const source=p=>JSON.stringify(readFileSync(p,'utf8'))
    const start=s.indexOf('const control=await openOrbit(binary,')
    if(start<0)throw Error('Expected opening comparison')
    s=s.slice(0,start)+`
const control=await openOrbit(binary,${source(left)})
let orbit
const report={device:control.architecture,runs:[]}
try{
    orbit=await openOrbit(binary,${source(right)})
    for(const {request,power} of cases){
        let ref
        for(let pair=0;pair<7;pair++){
            for(const variant of [pair%2,1-pair%2]){
                const r=variant?orbit:control
                const sample=await r.previewGrid(request,1n,()=>1n,{limit:65536,opening:${mode==='opening'}})
                const gpu=await r.elapsed()
                if(sample.windows!==1)throw Error('Expected a single dispatch')
                ref??=sample.samples
                const mismatch=ref.findIndex((n,i)=>n!==sample.samples[i])
                if(mismatch!==-1)throw Error('Sample mismatch '+power+' '+mismatch)
                report.runs.push({power,pair,variant,gpu,dispatch:sample.dispatchMs,skip:sample.skipped})
            }
        }
    }
    return report
}finally{control.close();orbit?.close()}
}`
    console.log(s)
    process.exit(0)
}
s=s.slice(0,s.indexOf('    for(const {power,request,checks}'))+`
    ${readFileSync(new URL('./texture-probe.js',import.meta.url),'utf8')}
    const lut=await textureProbe((await WebAssembly.instantiate(binary,{env:{sys_wasm_log_u64(){},receive_input(){},__fe_revert(){throw Error('revert')}}})).instance.exports)
    try{
    for(const budget of [1,128,512,cases[0].request[1]]){
        const request=cases[0].request.slice()
        request[1]=budget
        let ref
        for(const distance of [false,true,true,false,false,true,true,false]){
            const r=distance?orbit:control
            const sample=await r.previewGrid(request,1n,()=>1n,{limit:65536,opening:distance})
            const gpu=await r.elapsed()
            if(sample.windows!==1)throw Error('Expected a single dispatch')
            ref??=sample.counts
            if(ref.some((n,i)=>n!==sample.counts[i]))throw Error('Counts differ')
            const startColour=performance.now()
            const {rgba}=await r.colourPreview(sample.samples,1n,()=>1n)
            const colour=performance.now()-startColour
            if(rgba.length!==ref.length)throw Error('Unexpected colour count')
            report.runs.push({budget,distance,gpu,colour,lut:await lut.run(sample.samples,rgba),dispatch:sample.dispatchMs,build:sample.buildMs})
        }
    }
    }finally{lut.close()}
    return report
}finally{control.close();orbit?.close()}
}`
console.log(s)
