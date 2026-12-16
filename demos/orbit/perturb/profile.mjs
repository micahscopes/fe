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
