// A measurement control only. Keep the production palette in Fe.
// Generate an async browser expression with the exhaustive Wasm bake.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
const data=readFileSync(join(process.argv[2],'orbit-palette.bin'))
const lookup=async bytes=>{
    const palette=new Uint32Array(Uint8Array.from(atob(bytes),c=>c.charCodeAt(0)).buffer)
    const a=await navigator.gpu.requestAdapter()
    const d=await a.requestDevice({requiredFeatures:['timestamp-query']})
    try{
        const U=GPUBufferUsage,n=2048*1082
        const buffer=(size,usage)=>d.createBuffer({size,usage})
        const src=buffer(n*4,U.STORAGE|U.COPY_DST)
        const lut=buffer(palette.byteLength,U.STORAGE|U.COPY_DST)
        const dst=buffer(n*4,U.STORAGE|U.COPY_SRC)
        const read=buffer(n*4,U.COPY_DST|U.MAP_READ)
        const resolve=buffer(16,U.QUERY_RESOLVE|U.COPY_SRC)
        const time=buffer(16,U.MAP_READ|U.COPY_DST)
        const querySet=d.createQuerySet({type:'timestamp',count:2})
        const input=Uint32Array.from({length:n},(_,i)=>
            i%3===0?0:i%3===1?0x40000000|(i&65535):0x1000000|((i*7919)&0xffffff))
        d.queue.writeBuffer(src,0,input)
        d.queue.writeBuffer(lut,0,palette)
        const code=`@group(0) @binding(0) var<storage,read> input:array<u32>;
@group(0) @binding(1) var<storage,read> lut:array<u32>;
@group(0) @binding(2) var<storage,read_write> pixels:array<u32>;
@compute @workgroup_size(128) fn main(@builtin(global_invocation_id) id:vec3u){
 let i=id.x;let s=input[i];if(s==0u){pixels[i]=lut[0];return;}
 let p=select(s&16777215u,(s&8191u)<<11u,(s&1073741824u)!=0u);
 let k=p>>12u;
 var j=lut[1+k];let end=lut[2+k];
 for(var a=0;a<4;a++){if(j+1>=end||lut[4100u+2*j]>p){break;}j++;}
 pixels[i]=lut[4099u+2*j];
}`

        const pipeline=await d.createComputePipelineAsync({
            layout:'auto',compute:{module:d.createShaderModule({code})}})
        const group=d.createBindGroup({layout:pipeline.getBindGroupLayout(0),
            entries:[src,lut,dst].map((buffer,binding)=>({binding,resource:{buffer}}))})
        const ms=[]
        for(let i=0;i<7;i++){
            const e=d.createCommandEncoder()
            const pass=e.beginComputePass({timestampWrites:{
                querySet,beginningOfPassWriteIndex:0,endOfPassWriteIndex:1}})
            pass.setPipeline(pipeline)
            pass.setBindGroup(0,group)
            pass.dispatchWorkgroups(n/128)
            pass.end()
            e.resolveQuerySet(querySet,0,2,resolve,0)
            e.copyBufferToBuffer(resolve,0,time,0,16)
            if(i===6)e.copyBufferToBuffer(dst,0,read,0,n*4)
            d.queue.submit([e.finish()])
            await time.mapAsync(GPUMapMode.READ)
            const [start,end]=new BigUint64Array(time.getMappedRange())
            ms.push(Number(end-start)/1e6)
            time.unmap()
        }
        await read.mapAsync(GPUMapMode.READ)
        const words=new Uint32Array(read.getMappedRange())
        for(let i=0;i<n;i++){
            const s=input[i],p=(s&0x40000000)?(s&8191)<<11:s&0xffffff
            let j=palette[1+(p>>12)]
            while(j+1<palette[2+(p>>12)]&&palette[4100+2*j]<=p)j++
            if(words[i]!==palette[s?4099+2*j:0])throw Error("mismatch "+i)
        }
        return {n,ms}
    }finally{d.destroy()}
}
console.log(`async()=> (${lookup})('${data.toString('base64')}')`)
