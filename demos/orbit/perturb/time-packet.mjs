import {completion} from './reply.mjs'
import {wordBinding} from '../../webidl-catalog/word-binding.mjs'
// Compare two packet readers or vary band partition with a single shader.
// Keep the timing hooks out of the shipped host.
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
const [module,...paths]=process.argv.slice(2)
const bands=paths.length===2&&paths[1]==='--bands'
if(bands)paths.pop()
if(!bands&&paths.length!==2)throw Error('Expected Wasm, shader and either another shader or --bands')
const bytes=readFileSync(module)
const manifest=JSON.parse(readFileSync(module.replace(/\.wasm$/,'.manifest.json')))
const shaders=paths.map(path=>readFileSync(path,'utf8'))
const hashes=[bytes,...shaders].map(v=>createHash('sha256').update(v).digest('hex'))
const local=name=>readFileSync(new URL(name,import.meta.url),'utf8')
let code=local('frame.js')
function hook(key,text){
    if(code.split(key).length!==2)throw Error(key)
    code=code.replace(key,()=>text)
}
hook('host.GPUAdapter_requestDevice(adapter)',"host.GPUAdapter_requestDevice(adapter,{requiredFeatures:['timestamp-query']})")
hook('    let pipe\n',`
    const querySet=d.createQuerySet({type:'timestamp',count:2})
    const resolve=buffer(16,U.QUERY_RESOLVE|U.COPY_SRC)
    const times=buffer(16,U.COPY_DST|U.MAP_READ)
    let pipe\n`)
hook('host.GPUCommandEncoder_beginComputePass(enc)',`host.GPUCommandEncoder_beginComputePass(enc,
    {timestampWrites:{querySet,beginningOfPassWriteIndex:0,endOfPassWriteIndex:1}})`)
hook('host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,0,read,0,size)',`
        enc.resolveQuerySet(querySet,0,2,resolve,0)
        host.GPUCommandEncoder_copyBufferToBuffer(enc,resolve,0,times,0,16)
        host.GPUCommandEncoder_copyBufferToBuffer(enc,dst,0,read,0,size)`)
hook('        if(words[n]!==sentinel',`
        await times.mapAsync(GPUMapMode.READ)
        const [begin,end]=new BigUint64Array(times.getMappedRange())
        times.unmap()
        if(end<=begin)throw Error('invalid timestamp')
        const gpu=Number(end-begin)/1e6
        if(words[n]!==sentinel`)
hook('return {width,height,counts','return {gpu,width,height,counts')
const prefix=`async()=>{
${local('../../shapes-const-probe/compact/gpu-host.js')}
${wordBinding(bytes,manifest,'orbit_frame',completion)}
${code}
const wasm=Uint8Array.from(atob('${bytes.toString('base64')}'),c=>c.charCodeAt(0))
const shaders=${JSON.stringify(shaders)}
const hashes=${JSON.stringify(hashes)}
`
const readers=`const devices=[], setup=[], samples=[]
try {
    for(const source of shaders){
        const t=performance.now()
        devices.push(await openOrbit(wasm,source))
        setup.push(performance.now()-t)
    }
    const {vendor,architecture}=devices[0]
    if(devices.some(d=>d.vendor!==vendor||d.architecture!==architecture))throw Error('adapter mismatch')
    const views=[
        [224,160,128,7,0,0,0xc0000000,0x80000000,0,0,0,0],
        [448,80,128,9,0,0,0xc0000000,0x80000000,0,0,0x19000000,0],
    ]
    for(const [view,request] of views.entries()){
        let expected
        for(let pair=-2;pair<12;pair++)for(const reader of pair%2?[1,0]:[0,1]){
            const t=performance.now()
            const {gpu,counts,colours,prefix,retries}=await devices[reader].frame(request)
            const wall=performance.now()-t
            expected??={counts,colours,prefix,retries}
            if(retries!==expected.retries||prefix!==expected.prefix||counts.length!==expected.counts.length||
                counts.some((x,i)=>x!==expected.counts[i]||colours[i]!==expected.colours[i]))throw Error('mismatch')
            if(pair>=0)samples.push({view,pair,reader,gpu,wall,prefix,retries})
        }
    }
    return {vendor,architecture,hashes,setup,views,samples}
}finally{for(const d of devices)d.close()}`
console.log(prefix+(bands?local('time-bands.js'):readers)+'\n}')
