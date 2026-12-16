// Emit a DevTools function for two self-contained previews. Timing resources
// are diagnostic only. Each concurrent profile gets its own query pair.
import {readFileSync} from 'node:fs'
const [before,after] = process.argv.slice(2,4).map(path=>readFileSync(path,'utf8'))
const options = html=>Array.from(html.matchAll(/<option data-entry='(\w+)' value='([^']+)'>/g),
    ([,entry,value])=>({dataset:{entry},value}))
const assets = html=>JSON.parse(html.match(/^const assets=(.+)$/m)[1])
const a=assets(before), b=assets(after)
if(JSON.stringify(options(before))!==JSON.stringify(options(after))||
    ['base','winner','wasm'].some(k=>a[k]!==b[k])) throw Error('unmatched inputs')
let runner=readFileSync(new URL('gpu-host.js',import.meta.url),'utf8')+'\n'+readFileSync(new URL('launch.js',import.meta.url),'utf8')
function replace(key,value){
    if(runner.split(key).length!==2)throw Error(key)
    runner=runner.replace(key,()=>value)
}
replace('host.GPUAdapter_requestDevice(adapter)', "host.GPUAdapter_requestDevice(adapter,{requiredFeatures:['timestamp-query']})")
replace('let queueState=base',`
    const querySet=device.createQuerySet({type:'timestamp',count:2})
    const resolve=host.GPUDevice_createBuffer(device,{size:16,usage:GPUBufferUsage.QUERY_RESOLVE|GPUBufferUsage.COPY_SRC})
    const times=host.GPUDevice_createBuffer(device,{size:16,usage:GPUBufferUsage.MAP_READ|GPUBufferUsage.COPY_DST})
    let queueState=base`)
replace('host.GPUCommandEncoder_beginComputePass(encoder)', 'host.GPUCommandEncoder_beginComputePass(encoder,{timestampWrites:{querySet,beginningOfPassWriteIndex:0,endOfPassWriteIndex:1}})')
replace('host.GPUQueue_submit(host.GPUDevice_get_queue(device),[host.GPUCommandEncoder_finish(encoder)])',`
    encoder.resolveQuerySet(querySet,0,2,resolve,0)
    host.GPUCommandEncoder_copyBufferToBuffer(encoder,resolve,0,times,0,16)
    host.GPUQueue_submit(host.GPUDevice_get_queue(device),[host.GPUCommandEncoder_finish(encoder)])`)
replace('await host.GPUBuffer_mapAsync(read,mode,offset,length)',`
    await Promise.all([host.GPUBuffer_mapAsync(read,mode,offset,length),times.mapAsync(GPUMapMode.READ)])
    const [start,end]=new BigUint64Array(times.getMappedRange())
    times.unmap()
    if(end<=start)throw Error('invalid timestamp')
    if(destination!==2) (samples[option.value]??=[]).push([vector,id,Number(end-start)])`)
replace('if(steps.length!==count)', 'times.destroy();resolve.destroy();querySet.destroy();if(steps.length!==count)')
console.log(`async()=>{
let samples
${runner}
const base=${JSON.stringify(a)},updated={...base,cached:${JSON.stringify(b.cached)},tile:${JSON.stringify(b.tile)}}
const options=${JSON.stringify(options(after))}
const results=[]
for(const variant of ${JSON.stringify([0,1,0,1,1,0,1,0,0,1].map(v=>process.argv[4]==="reverse"?1-v:v))}){
    samples={}
    const begin=performance.now()
    const {setup}=await runProfiles(variant?updated:base,options)
    results.push({variant,ms:performance.now()-begin,samples,setup})
}
return results
}`)
