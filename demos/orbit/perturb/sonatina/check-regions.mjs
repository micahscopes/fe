// Paired device-resident comparison. The only change between A and B
// is whether the producer may certify a whole region through the budget.
// The final host read checks results, never makes a scheduling decision.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {load} from '../home-oracle.mjs'
import assert from 'node:assert/strict'
const [dir,size='8']=process.argv.slice(2)
const edge=Number(size)
assert.ok([4,8,16,32].includes(edge))
const {req,indices}=JSON.parse(readFileSync(new URL('./camera-1000.json',import.meta.url)))
const capture=readFileSync(new URL('./rate.js',import.meta.url),'utf8')
const {api}=await load(dir,'sona_orbit')
const fixes=indices.map(i=>[i,api.orbit_refined(i,...req)>>>0])
const shader=name=>readFileSync(join(dir,name+'.wgsl'),'utf8')
const origins=[]
for(let y=483;y<1565;y+=edge)for(let x=0;x<2048;x+=edge)origins.push(y*2048+x)
const expected=origins.map(i=>api.orbit_region(i,1,edge,...req)>>>0)
for(let k=0;k<origins.length;k+=127){
    const first=origins[k]
    assert.equal(api.orbit_region(first,0,edge,...req),first)
    for(const lane of [0,edge-1,edge*(edge-1),edge*edge-1]){
        const i=first+Math.floor(lane/edge)*2048+lane%edge
        assert.equal(api.orbit_child(expected[k],lane,edge,...req),api.orbit_refined(i,...req))
    }
}
assert.throws(()=>api.orbit_region(2048**2,1,edge,...req),/revert/)
assert.throws(()=>api.orbit_child(origins[0],edge**2,edge,...req),/revert/)
console.error({edge,regions:origins.length,accepted:expected.filter(x=>x>>>31).length})
if(process.env.CASES_ONLY)process.exit(0)
// Only the acceptance bits are needed by the verifier. Inputs are
// generated without them. The device must compute them on every run.
const bits=expected.map(x=>x>>>31).join('')
async function compare(capture,req,fixes,edge,bits,parentCode,childCode){
    const reference=await capture('capture')
    const [width]=req,offset=483*width,fanout=edge*edge,cols=width/edge
    const n=bits.length,children=(n+1)*fanout
    for(const [i,sample] of fixes){
        if(reference[i-offset]!==0xffffffff||sample===0xffffffff)throw Error('Invalid reference')
        reference[i-offset]=sample
    }
    if(reference.includes(0xffffffff))throw Error('Incomplete reference')
    const positions=Uint32Array.from({length:n+1},(_,i)=>i===n?width*width:
        offset+Math.floor(i/cols)*edge*width+i%cols*edge)
    const adapter=await navigator.gpu.requestAdapter()
    const device=await adapter.requestDevice({requiredFeatures:['timestamp-query']})
    try{
        const queue=device.queue,U=GPUBufferUsage,sentinel=0xdeadbeef
        const make=(size,usage)=>device.createBuffer({size,usage})
        const input=words=>{
            const b=make(words.byteLength,U.STORAGE|U.COPY_DST)
            queue.writeBuffer(b,0,words)
            return b
        }
        const src=input(positions),args=input(Uint32Array.of(0,edge,...req))
        const params=input(Uint32Array.of(edge,...req))
        const plane=len=>make(4*len,U.STORAGE|U.COPY_DST|U.COPY_SRC)
        const regions=plane(n+1),prior=plane(n+1)
        const values=plane(children+1),faults=plane(children+1)
        const pipeline=code=>device.createComputePipelineAsync({
            layout:'auto',compute:{module:device.createShaderModule({code})}})
        const parent=await pipeline(parentCode),child=await pipeline(childCode)
        const bind=(pipe,resources)=>device.createBindGroup({layout:pipe.getBindGroupLayout(0),
            entries:resources.map((resource,binding)=>({binding,resource}))})
        const initial=bind(parent,[src,regions,prior,args].map(buffer=>({buffer})))
        // Align slices to the storage-buffer offset requirement. Include
        // one rejected producer at the end and guard all of its children.
        const groups=[],step=65536/fanout
        for(let first=0;first<n+1;first+=step){
            const count=Math.min(n+1-first,step)
            const slice=(buffer,scale)=>({buffer,offset:4*first*scale,size:4*count*scale})
            groups.push({count:count*fanout,group:bind(child,[
                slice(regions,1),slice(values,fanout),slice(faults,fanout),{buffer:params},slice(prior,1)])})
        }
        const passes=groups.length+1
        const querySet=device.createQuerySet({type:'timestamp',count:2*passes})
        const times=make(16*passes,U.QUERY_RESOLVE|U.COPY_SRC)
        const read=make(8*(n+2+children)+16*passes,U.MAP_READ|U.COPY_DST)
        function submit(pipe,group,count,i){
            const enc=device.createCommandEncoder()
            const pass=enc.beginComputePass({timestampWrites:{
                querySet,beginningOfPassWriteIndex:i*2,endOfPassWriteIndex:i*2+1}})
            pass.setPipeline(pipe)
            pass.setBindGroup(0,group)
            pass.dispatchWorkgroups(Math.ceil(count/16))
            pass.end()
            queue.submit([enc.finish()])
        }
        const rows=[]
        for(const enabled of [1,0,1,1,0,0,1]){
            queue.writeBuffer(args,0,Uint32Array.of(enabled))
            for(const b of [regions,prior,values,faults])queue.writeBuffer(b,0,new Uint32Array(b.size/4).fill(sentinel))
            await queue.onSubmittedWorkDone()
            const start=performance.now()
            submit(parent,initial,n+1,0)
            for(const [i,{group,count}] of groups.entries()){
                submit(child,group,count,i+1)
                // Limit queued time without observing any pixel.
                await queue.onSubmittedWorkDone()
            }
            const done=performance.now()
            const enc=device.createCommandEncoder()
            enc.resolveQuerySet(querySet,0,2*passes,times,0)
            let cursor=0
            for(const b of [regions,prior,values,faults,times]){
                enc.copyBufferToBuffer(b,0,read,cursor,b.size)
                cursor+=b.size
            }
            queue.submit([enc.finish()])
            await read.mapAsync(GPUMapMode.READ)
            const end=performance.now(),data=read.getMappedRange()
            const words=new Uint32Array(data)
            const timestamps=new BigUint64Array(data,cursor-times.size)
            const ms=i=>Number(timestamps[2*i+1]-timestamps[2*i])/1e6
            let gpu=0,checked=0
            for(let i=0;i<passes;i++)gpu+=ms(i)
            const base=2*(n+1),status=base+children+1
            for(let t=0;t<=n;t++){
                const expected=t===n?sentinel:(positions[t]|(enabled*Number(bits[t])<<31))>>>0
                if(words[t]!==expected||words[n+1+t]!==Number(t===n))throw Error('Bad region '+t)
                for(let j=0;j<fanout;j++){
                    const k=t*fanout+j,value=words[base+k]
                    if(words[status+k]!==Number(t===n))throw Error('Child fault '+k)
                    if(t===n){
                        if(value!==sentinel)throw Error('Failed parent published a child')
                        continue
                    }
                    const i=positions[t]-offset+Math.floor(j/edge)*width+j%edge
                    if(i>=reference.length)continue
                    if(reference[i]!==value)throw Error('Wrong visible sample '+i)
                    checked++
                }
            }
            if(words[base+children]!==sentinel||words[status+children]!==sentinel||checked!==reference.length)
                throw Error('Guard or coverage failure')
            rows.push([enabled,ms(0),gpu,done-start,end-start])
            read.unmap()
        }
        return {edge,matched:reference.length,rows}
    }finally{device.destroy()}
}
console.log(`async()=> (${compare})((${capture}),${JSON.stringify(req)},${JSON.stringify(fixes)},${edge},"${bits}",${JSON.stringify(shader('orbit_region'))},${JSON.stringify(shader('child-'+edge))})`)
