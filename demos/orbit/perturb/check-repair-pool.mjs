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
        'const closed=false,compiled=null;'+body+';return repairPreview')({hardwareConcurrency:12},repairs,retryPort)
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
