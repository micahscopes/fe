// Probe the cost and coverage of one certified prefix per tile.
// Everything after the timestamp queries is independent validation.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {load} from '../home-oracle.mjs'
import {replay} from './replay.mjs'
const dir=process.argv[2]
const {api}=await load(dir,'sona_orbit')
const {req,indices}=JSON.parse(readFileSync(new URL('./camera-1000.json',import.meta.url)))
const fixes=indices.map(i=>[i,api.orbit_refined(i,...req)>>>0])
const code=readFileSync(join(dir,'orbit_tile.wgsl'),'utf8')
const capture=readFileSync(new URL('./rate.js',import.meta.url),'utf8')
const edges=[32,16,8,4]
const first=483,last=1565,width=2048
const interior=new Uint8Array(width*(last-first))
const center=i=>(req[i+3]>>>31?-1:1)*(req[i+2]/2**32+req[i+1]/2**64+req[i]/2**96)
const zoom=new Float32Array(Uint32Array.of(req[2]).buffer)[0]
for(let y=first;y<last;y++)for(let x=0;x<width;x++){
    const a=center(3)+(2*x+1-width)*zoom/width,b=center(7)-(2*y+1-width)*zoom/width
    interior[(y-first)*width+x]=api.orbit_interior((a<0?0x80000000:0)|
        (Math.trunc(Math.abs(a)*32768)<<15)|Math.trunc(Math.abs(b)*32768))
}
const runs=[]
for(const edge of edges){
    const positions=[],prefixes=[]
    let covered=0,extra=0,steps=0
    for(let y=first;y<last;y+=edge)for(let x=0;x<width;x+=edge){
        const i=(y+edge/2)*width+x+edge/2
        const n=api.orbit_tile(i,edge,...req)
        assert.ok(n>=0&&n<=req[1])
        positions.push(i)
        prefixes.push(n)
        steps+=n
        if(n===req[1]){
            for(let j=y;j<Math.min(y+edge,last);j++)for(let k=x;k<x+edge;k++){
                covered++
                extra+=1-interior[(j-first)*width+k]
            }
        }
    }
    // A single diagnostic digest for fast Wasm comparison. The native
    // 8-wide replay compares every returned word, including a bad index.
    const hash=prefixes.reduce((h,n)=>Math.imul(h^n,16777619),0)
    console.error({edge,tiles:positions.length,steps,covered,extra,hash})
    runs.push({edge,hash})
    if(edge===8){
        replay(dir,'orbit_tile',[...positions,width*width],[...prefixes.map(n=>[0,n]),[1,0]],false,[edge,...req])
    }
}
async function check(code,req,fixes,capture,runs){
    const ref=await capture('capture')
    const first=483,width=2048,height=1082
    for(const [i,s] of fixes){
        if(ref[i-width*first]!==0xffffffff||s===0xffffffff)throw Error('Unexpected reference')
        ref[i-width*first]=s
    }
    if(ref.includes(0xffffffff))throw Error('Unresolved reference')
    const adapter=await navigator.gpu.requestAdapter()
    const d=await adapter.requestDevice({requiredFeatures:['timestamp-query']})
    try{
        const pipe=await d.createComputePipelineAsync({layout:'auto',compute:{module:d.createShaderModule({code})}})
        const U=GPUBufferUsage,buffer=(size,usage)=>d.createBuffer({size,usage})
        const rows=[]
        for(const {edge,hash} of runs){
            const cols=width/edge,n=cols*Math.ceil(height/edge)
            const indices=Uint32Array.from({length:n},(_,k)=>
                (first+Math.floor(k/cols)*edge+edge/2)*width+k%cols*edge+edge/2)
            const params=Uint32Array.from([edge,...req])
            const src=buffer(4*n,U.STORAGE|U.COPY_DST)
            const shared=buffer(params.byteLength,U.STORAGE|U.COPY_DST)
            const dst=buffer(4*n,U.STORAGE|U.COPY_SRC)
            const status=buffer(4*n,U.STORAGE|U.COPY_SRC|U.COPY_DST)
            const times=buffer(16,U.QUERY_RESOLVE|U.COPY_SRC)
            const querySet=d.createQuerySet({type:'timestamp',count:2})
            const read=buffer(8*n+16,U.MAP_READ|U.COPY_DST)
            const group=d.createBindGroup({layout:pipe.getBindGroupLayout(0),
                entries:[src,dst,status,shared].map((buffer,binding)=>({binding,resource:{buffer}}))})
            d.queue.writeBuffer(src,0,indices)
            d.queue.writeBuffer(shared,0,params)
            const gpuMs=[]
            for(let k=0;k<4;k++){
                d.queue.writeBuffer(status,0,new Uint32Array(n).fill(0xffffffff))
                const enc=d.createCommandEncoder()
                const pass=enc.beginComputePass({timestampWrites:{
                    querySet,beginningOfPassWriteIndex:0,endOfPassWriteIndex:1}})
                pass.setPipeline(pipe)
                pass.setBindGroup(0,group)
                pass.dispatchWorkgroups(Math.ceil(n/16))
                pass.end()
                enc.resolveQuerySet(querySet,0,2,times,0)
                enc.copyBufferToBuffer(times,0,read,8*n,16)
                enc.copyBufferToBuffer(dst,0,read,0,4*n)
                enc.copyBufferToBuffer(status,0,read,4*n,4*n)
                d.queue.submit([enc.finish()])
                await read.mapAsync(GPUMapMode.READ)
                const data=read.getMappedRange()
                const [start,end]=new BigUint64Array(data,8*n)
                if(k)gpuMs.push(Number(end-start)/1e6)
                const words=new Uint32Array(data,0,n)
                if(new Uint32Array(data,4*n,n).some(x=>x))throw Error('Shader fault')
                if(words.reduce((h,v)=>Math.imul(h^v,16777619),0)!==hash)throw Error('Wasm mismatch')
                if(k===3){
                    let checked=0,covered=0
                    for(let tile=0;tile<n;tile++){
                        const x=tile%cols*edge,y=Math.floor(tile/cols)*edge
                        for(let j=y;j<Math.min(y+edge,height);j++)for(let i=x;i<x+edge;i++){
                            const count=ref[j*width+i]>>>16
                            if(count&&count<=words[tile])throw Error('Skipped escape '+(j*width+i))
                            if(words[tile]===req[1])covered++
                            checked++
                        }
                    }
                    if(checked!==ref.length)throw Error('Wrong crop')
                    rows.push({edge,checked,covered,gpuMs})
                }
                read.unmap()
            }
        }
        return rows
    }finally{d.destroy()}
}
console.log(`async()=> (${check})(${JSON.stringify(code)},${JSON.stringify(req)},${JSON.stringify(fixes)},(${capture}),${JSON.stringify(runs)})`)
