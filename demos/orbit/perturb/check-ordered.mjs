import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
const source=readFileSync(new URL('./ordered.js',import.meta.url),'utf8')
const orderedJobs=new Function(source+'\nreturn orderedJobs')()

// Pass zero protects the first paint. Pass one may overlap the GPU
// stage of pass two, never its worker or the next camera's GPU stage.
for(const stop of ['normal','rejected','cancel','worker','consumer']){
    const controller=new AbortController(),events=[],painted=[]
    let release,drained=false
    const gate=new Promise(resolve=>release=resolve)
    function request(i){
        if(i===3)return
        return {overlap:i===1,async start(){
            events.push('start'+i)
            if(i===2){
                await gate
                drained=true
                if(stop==='rejected'||stop==='worker')throw Error('device')
            }
            return async()=>{
                events.push('resolve'+i)
                if(i===1&&stop==='worker')throw Error('worker')
                if(i===1&&stop==='cancel')controller.abort()
                return i
            }
        }}
    }
    const render=(async()=>{
        for await(const {value} of orderedJobs(request,controller.signal)){
            painted.push(value)
            events.push('paint'+value)
            if(value===1&&stop==='consumer')break
        }
    })()
    let settled=false
    render.then(()=>settled=true,()=>settled=true)
    await new Promise(r=>setImmediate(r))
    assert.deepEqual(events.slice(0,6),['start0','resolve0','paint0','start1','start2','resolve1'])
    assert.equal(settled,false)
    release()
    if(stop==='rejected')await assert.rejects(render,/device/)
    else if(stop==='worker')await assert.rejects(render,/worker/)
    else await render
    assert.equal(drained,true)
    assert.deepEqual(painted,stop==='normal'?[0,1,2]:['worker','cancel'].includes(stop)?[0]:[0,1])
}
console.log('Ordered sampling passed completion, cancellation, device, worker and consumer stops')
