// Exercise the renderer's scheduling with deliberately reordered replies.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
const source=readFileSync(new URL('frame.js',import.meta.url),'utf8')
const body=source.slice(source.indexOf('    async function repairPreview'),source.indexOf('    async function frame(view'))
for(const action of ['complete','abort','change','fail']){
    const repairs=new Set(),controller=new AbortController(),out=new Map()
    const holes=Array.from({length:259},(_,i)=>7*i+3)
    const view=[840],requests=[]
    let epoch=1n,opened=0,stopped=0
    function retryPort(){
        opened++
        let cancel
        return {
            run(indices,tag,e,v){
                assert.equal(v,view)
                assert.equal(e,1n)
                assert.equal(tag,-1)
                return new Promise((resolve,reject)=>{
                    cancel=reject
                    requests.push(()=>resolve({rgba:indices.map(i=>i+1)}))
                })
            },
            stop(){stopped++;cancel?.(Error('stopped'))},
        }
    }
    const repair=new Function('navigator','repairs','retryPort',
        'const closed=false,compiled=null,repairShader=null;'+body+';return repairPreview')({hardwareConcurrency:12},repairs,retryPort)
    const done=repair(view,holes,1n,()=>epoch,controller.signal,(indices,rgba)=>{
        if(action==='fail')throw Error('paint failed')
        for(let j=0;j<indices.length;j++){
            assert.ok(!out.has(indices[j]))
            out.set(indices[j],rgba[j])
        }
    })
    assert.equal(opened,4)
    if(action==='abort')controller.abort()
    if(action==='change')epoch++
    while(requests.length){
        requests.pop()()
        await Promise.resolve()
    }
    if(action==='complete'){
        await done
        for(const i of holes)assert.equal(out.get(i),i+1)
    }else{
        await assert.rejects(done,/stopped|Superseded|paint failed/)
        assert.equal(out.size,0)
    }
    assert.equal(repairs.size,0)
    assert.ok(stopped>=opened)
}
console.log('Repair pool passed reordering, abort, epoch change and paint failure')

// The sparse GPU pass may transfer only explicitly undecided indices
// to Wasm. A device fault or a stale epoch invalidates the whole reply.
for(const action of ['mixed','abort','fault','unsupported']){
    const controller=new AbortController(),painted=[],fallback=[]
    let calls=0
    const run=new Function('compile','checkedSamples','colourPreview','repairOnCpu','console',
        'const closed=false,repairShader="shader";let repairPipeline;'+
        body.slice(0,body.indexOf('    async function repairOnCpu'))+';return repairPreview')(
        async()=>{if(action==='unsupported')throw Error('compile');return 42},
        async(pipeline,view,indices)=>{
            calls++
            assert.equal(pipeline,42)
            assert.ok(indices.length<=4096)
            if(action==='abort')controller.abort()
            if(action==='fault')throw Error('device fault')
            return indices.map(x=>x%1024===0?0xffffffff:x)
        },
        async values=>({rgba:values}),
        async(view,indices)=>fallback.push(...indices),
        {warn(){}},
    )
    const holes=Array.from({length:4100},(_,i)=>i)
    const done=run([840],holes,1n,()=>1n,controller.signal,(indices,rgba)=>{
        assert.deepEqual(indices,[...rgba])
        painted.push(...indices)
    })
    if(action==='abort'||action==='fault'){
        await assert.rejects(done,/Superseded|device fault/)
        assert.equal(painted.length+fallback.length,0)
    }else{
        await done
        assert.equal(calls,action==='mixed'?2:0)
        assert.deepEqual(fallback,action==='mixed'?holes.filter(x=>x%1024===0):holes)
        assert.deepEqual([...painted,...fallback].sort((a,b)=>a-b),holes)
    }
}
console.log('Sparse GPU repair passed split, cancellation, fault and unsupported compiler')
