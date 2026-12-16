// Diagnostic fixture for the four CTFE representation choices.
// Cross a workgroup boundary and keep the last 63 lanes inactive.
async function checkProducts(shaders, baseline=null, rounds=baseline?10:0) {
    if(!Number.isSafeInteger(rounds)||rounds<0)throw Error('invalid measurement count')
    const adapter = await navigator.gpu.requestAdapter()
    const device = await adapter.requestDevice({requiredFeatures:rounds?['timestamp-query']:[]})
    const {vendor, architecture} = adapter.info
    const n = 65 * 16, poison = 0xdeadbeef
    const a = Uint32Array.from({length:n}, (_,i)=>Math.imul(i,2654435761))
    const b = Uint32Array.from({length:n}, (_,i)=>0xffffffff-Math.imul(i,13007))
    const expected = new Uint32Array(n+1)
    expected[n] = poison
    for(let base=0;base<n;base+=16) {
        for(let k=0;k<16;k++) {
            let sum=0n
            for(let i=0;i<16;i++)
                sum+=BigInt(a[base+i])*BigInt(b[base+((k-i+16)%16)])
            expected[base+k]=Number(sum%2013265921n)
        }
    }
    const U=GPUBufferUsage
    const data = words => {
        const buf=device.createBuffer({size:words.byteLength,usage:U.STORAGE|U.COPY_DST|U.COPY_SRC})
        device.queue.writeBuffer(buf,0,words)
        return buf
    }
    const results={}
    try {
        const left=data(a),right=data(b)
        const names=['poly_cc','poly_mc','poly_cm','poly_mm']
        const runs=[]
        for(const name of names) {
          for(const [variant,source] of baseline ? [['before',baseline],['after',shaders]] : [['after',shaders]]) {
            if(variant==='before' && name==='poly_cm' && !source[name])continue
            const key=variant+'_'+name

            const module=device.createShaderModule({code:source[name]})
            const pipeline=await device.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint:'main'}})
            const group=(index,bs)=>device.createBindGroup({
                layout:pipeline.getBindGroupLayout(index),
                entries:bs.map((buffer,binding)=>({binding,resource:{buffer}}))
            })
            const dst=data(new Uint32Array(n+1).fill(poison)),status=data(new Uint32Array(1))
            const read=device.createBuffer({size:4*(n+2)+16,usage:U.COPY_DST|U.MAP_READ})
            const bindings=[group(0,[left,dst,right]),group(1,[status])]
            const query=rounds?device.createQuerySet({type:'timestamp',count:2}):null
            const times=rounds?device.createBuffer({size:16,usage:U.QUERY_RESOLVE|U.COPY_SRC}):null
            const rec={products:n/16,coefficients:n,ns:[],ms:[]}
            results[key]=rec
            runs.push(async round=>{
                device.queue.writeBuffer(dst,0,new Uint32Array(n+1).fill(poison))
                device.queue.writeBuffer(status,0,new Uint32Array(1))
                const start=performance.now()
                const enc=device.createCommandEncoder()
                const pass=enc.beginComputePass(query?{timestampWrites:{
                    querySet:query,beginningOfPassWriteIndex:0,endOfPassWriteIndex:1
                }}:{})
                pass.setPipeline(pipeline)
                pass.setBindGroup(0,bindings[0])
                pass.setBindGroup(1,bindings[1])
                pass.dispatchWorkgroups(2)
                pass.end()
                enc.copyBufferToBuffer(dst,0,read,0,4*(n+1))
                enc.copyBufferToBuffer(status,0,read,4*(n+1),4)
                if(query){
                    enc.resolveQuerySet(query,0,2,times,0)
                    enc.copyBufferToBuffer(times,0,read,4*(n+2),16)
                }
                device.queue.submit([enc.finish()])
                await read.mapAsync(GPUMapMode.READ)
                const elapsed=performance.now()-start
                const got=new Uint32Array(read.getMappedRange())
                if(got[n+1]) throw Error(name+' fault '+got[n+1])
                for(let i=0;i<=n;i++) if(got[i]!==expected[i])
                    throw Error(name+' word '+i+' got '+got[i]+' expected '+expected[i])
                rec.guard=got[n]
                rec.status=got[n+1]
                if(query && round>0){
                    const [begin,end]=new BigUint64Array(got.buffer,4*(n+2),2)
                    rec.ns.push(Number(end-begin))
                    rec.ms.push(elapsed)
                }
                read.unmap()
            })
          }
        }
        for(let round=0;round<=rounds;round++)
            for(const run of round%2 ? [...runs].reverse() : runs) await run(round)
        return {vendor,architecture,results}
    } finally { device.destroy() }
}
