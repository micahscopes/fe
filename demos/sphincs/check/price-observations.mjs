// Compare two complete programs for a late reader. CPU fixtures are
// exported by sphincs_permutation. Only public, synthetic inputs are used.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {createHash} from 'node:crypto'
const [dir,kind,order]=process.argv.slice(2)
assert.ok(['rounds','chains','packed'].includes(kind))
assert.ok(['forward','reverse','manifest'].includes(order))
const read=name=>readFileSync(join(dir,name))
const hash=data=>createHash('sha256').update(data).digest('hex')
const rounds=kind==='rounds', lanes=rounds?4096:2304, total=rounds?24:15
const bytes=lanes*(rounds?200:20)
const family=rounds?'rounds':'chains'
const table=JSON.parse(read('observed_'+family+'.plan'))
assert.equal(table.length,3*(total-1))
const checkpoints=[total/3,2*total/3]
const routes=checkpoints.map(k=>{
    const [cut,a,b]=table.slice(3*(k-1),3*k)
    assert.deepEqual([cut,a,b],[Math.floor(total/2),...checkpoints])
    return [[cut,total],[a,b,total]]
})
if(kind==='packed'){
    const cuts=JSON.parse(read('cuts.plan'))
    for(const k of checkpoints)assert.deepEqual(cuts.slice(2*(k-1),2*k),checkpoints)
}
const sources=['observed_'+family,kind==='packed'?'cuts':'split_'+family].map(name=>read(name+'.wgsl').toString())
const expected={}
const chain=!rounds&&read('cuts.expected')
if(chain)assert.equal(chain.length,bytes*total)
for(const end of [...checkpoints,total]){
    const data=rounds?read('rounds-'+end+'.expected'):chain.subarray((end-1)*bytes,end*bytes)
    assert.equal(data.length,bytes)
    expected[end]=hash(data)
}
const header=rounds?12:40
const {data}=fixture(header,bytes,lanes)
if(rounds)assert.deepEqual(Buffer.from(data.subarray(header)),read('rounds-0.expected'))
const manifest={kind,lanes,bytes,header,checkpoints,routes,expected,input:hash(data),hashes:sources.map(hash)}
if(order==='manifest')console.log(JSON.stringify(manifest))
else{
    const hostSource=readFileSync(new URL('../../shapes-const-probe/compact/gpu-host.js',import.meta.url),'utf8')
    console.log('async()=>{'+hostSource+'\n'+fixture.toString()+'\nreturn ('+measure.toString()+')('+JSON.stringify(manifest)+','+
        JSON.stringify(sources)+','+JSON.stringify(order)+')}')
}

function fixture(header,bytes,lanes){
    const data=new Uint8Array(header+bytes),meta=new Uint32Array(data.buffer,0,header/4)
    meta[0]=lanes
    if(header===12){
        const states=new Uint32Array(data.buffer,header)
        for(let i=0;i<states.length;i++)states[i]=Math.imul(i,2654435761)
    }else{
        meta[8]=0x0abcdef0>>>5
        for(let i=0;i<18;i++)data[12+i]=i
        for(let j=0;j<lanes;j++)for(let i=0;i<18;i++)data[header+20*j+i]=j*37+(j>>>8)+i*13
    }
    return {data,meta}
}

// Generate input locally to avoid timing browser transport of test data.
async function measure(manifest,sources,order){
    const {lanes,bytes,header,checkpoints,routes,expected}=manifest
    const {data,meta}=fixture(header,bytes,lanes)
    const hash=async a=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',a)),
        b=>b.toString(16).padStart(2,'0')).join('')
    if(await hash(data)!==manifest.input)throw Error('input')
    const adapter=await host.GPU_requestAdapter(host.Navigator_get_gpu(navigator))
    if(!adapter||adapter.info.isFallbackAdapter)throw Error('hardware required')
    const d=await host.GPUAdapter_requestDevice(adapter,{requiredFeatures:['timestamp-query']})
    const queue=host.GPUDevice_get_queue(d),U=GPUBufferUsage
    const buffer=(size,usage)=>host.GPUDevice_createBuffer(d,{size,usage})
    const storage=size=>buffer(size,U.STORAGE|U.COPY_SRC|U.COPY_DST)
    const samples=[],guard=0xdeadbeef
    try{
        host.GPUDevice_pushErrorScope(d,'validation')
        const querySet=d.createQuerySet({type:'timestamp',count:6})
        const times=buffer(48,U.QUERY_RESOLVE|U.COPY_SRC)
        const reader=buffer(2*bytes+64,U.MAP_READ|U.COPY_DST)
        const status=storage(4)
        const jobs=[]
        for(const [mode,code] of sources.entries()){
            const module=host.GPUDevice_createShaderModule(d,{code})
            const pipeline=await host.GPUDevice_createComputePipelineAsync(d,{
                layout:'auto',compute:{module,entryPoint:'main'}})
            const bind=(i,buffers)=>host.GPUDevice_createBindGroup(d,{
                layout:host.GPUComputePipeline_getBindGroupLayout(pipeline,i),
                entries:buffers.map((buffer,binding)=>({binding,resource:{buffer}}))})
            const flags=bind(1,[status])
            const size=mode?bytes:2*bytes
            const output=storage(size+4)
            const passes=Array.from({length:mode?3:2},()=>{
                const input=storage(data.length)
                return {input,group:bind(0,[input,output])}
            })
            const poison=new Uint32Array(size/4+1).fill(guard)
            jobs.push(async(j,round)=>{
                const k=checkpoints[j],ends=routes[j][mode],n=ends.length
                host.GPUDevice_pushErrorScope(d,'validation')
                host.GPUQueue_writeBuffer(queue,output,0,poison)
                const begin=performance.now()
                const enc=host.GPUDevice_createCommandEncoder(d)
                host.GPUCommandEncoder_clearBuffer(enc,status)
                for(const [i,{input,group}] of passes.entries()){
                    meta[2]=i?ends[i-1]:0
                    meta[header===12?1:9]=k
                    host.GPUQueue_writeBuffer(queue,input,0,i?meta:data)
                    if(i)host.GPUCommandEncoder_copyBufferToBuffer(enc,output,0,input,header,bytes)
                    const pass=host.GPUCommandEncoder_beginComputePass(enc,{timestampWrites:{
                        querySet,beginningOfPassWriteIndex:2*i,endOfPassWriteIndex:2*i+1}})
                    host.GPUComputePassEncoder_setPipeline(pass,pipeline)
                    host.GPUComputePassEncoder_setBindGroup(pass,0,group)
                    host.GPUComputePassEncoder_setBindGroup(pass,1,flags)
                    host.GPUComputePassEncoder_dispatchWorkgroups(pass,lanes/64)
                    host.GPUComputePassEncoder_end(pass)
                    if(mode&&ends[i]===k)host.GPUCommandEncoder_copyBufferToBuffer(enc,output,0,reader,bytes,bytes)
                }
                host.GPUCommandEncoder_copyBufferToBuffer(enc,output,0,reader,0,size)
                enc.resolveQuerySet(querySet,0,2*n,times,0)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,times,0,reader,2*bytes,n*16)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,status,0,reader,2*bytes+48,4)
                host.GPUCommandEncoder_copyBufferToBuffer(enc,output,size,reader,2*bytes+52,4)
                host.GPUQueue_submit(queue,[host.GPUCommandEncoder_finish(enc)])
                await host.GPUBuffer_mapAsync(reader,GPUMapMode.READ)
                try{
                    const result=host.GPUBuffer_getMappedRange(reader)
                    const ms=performance.now()-begin
                    const [fault,last]=new Uint32Array(result,2*bytes+48,2)
                    if(fault||last!==guard)throw Error('fault or guard')
                    const t=new BigUint64Array(result,2*bytes,2*n)
                    const ns=ends.map((_,i)=>Number(t[2*i+1]-t[2*i]))
                    const span=Number(t[2*n-1]-t[0])
                    if(ns.some(x=>x<=0)||span<ns.reduce((a,b)=>a+b))throw Error('timestamp')
                    if(await hash(result.slice(0,bytes))!==expected[ends[n-1]]||
                       await hash(result.slice(bytes,2*bytes))!==expected[k])throw Error('oracle '+k+' mode '+mode)
                    if(round>=0)samples.push({mode,k,round,ms,ns,span})
                }finally{host.GPUBuffer_unmap(reader)}
                const error=await host.GPUDevice_popErrorScope(d)
                if(error)throw Error(error.message)
            })
        }
        const error=await host.GPUDevice_popErrorScope(d)
        if(error)throw Error(error.message)
        const reverse=Number(order==='reverse')
        for(let round=-2;round<12;round++)for(const j of reverse?[1,0]:[0,1]){
            for(const mode of (round+j+reverse)%2?[1,0]:[0,1])await jobs[mode](j,round)
        }
        return {manifest,order,vendor:adapter.info.vendor,architecture:adapter.info.architecture,samples}
    }finally{host.GPUDevice_destroy(d)}
}
