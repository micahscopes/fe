// Emit a self-contained browser probe or the identical launch data for
// independent enumeration. Fe picks the plans. The order control varies cuts.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
const [dir,mode,control]=process.argv.slice(2)
assert.ok(['json','forward','reverse'].includes(mode))
const read=name=>readFileSync(join(dir,name))
const wasm=read('shapes_const_compact.wasm')
let words=[]
const {instance:{exports:fe}}=await WebAssembly.instantiate(wasm,{env:{
    __fe_revert(){throw Error('Fe trap')},sys_wasm_log_u64:x=>words.push(Number(x))
}})
let plans={}
const masks=[1,2,3,4,7]
for(const visible of [0,1])for(const [index,mask] of masks.entries()){
    words=[]
    const count=fe.tile_launches(index,visible)
    assert.ok(count>0&&count<=16&&words.length===2+4*count)
    const [cost,word]=words
    const steps=[]
    let covered=0, packed=0
    for(let i=0;i<count;i++){
        const [start,width,groups,publish]=words.slice(2+4*i,6+4*i)
        assert.equal(start,covered)
        assert.ok([1,2,7].includes(width))
        const tiles=width===7?512/groups:0
        if(tiles)assert.ok([1,2,4].includes(tiles)&&(mask&tiles))
        else assert.equal(groups,1024/(1<<width))
        if(!i&&visible)assert.equal(width,1)
        assert.equal(publish,i===count-1?2:!i&&visible?1:0)
        packed|=(width===7?3:width)<<(2*i)
        steps.push({start,width,groups,publish,tiles})
        covered+=width
    }
    assert.equal(covered,16)
    assert.equal(packed>>>0,word)
    plans['mask'+mask+'@'+(visible?'exposed':'measured')]={cost,word,steps}
}
for(const args of [[5,0],[0,2],[-1,0]]){
    words=[]
    assert.equal(fe.tile_launches(...args),0)
    assert.deepEqual(words,[])
}
// Diagnostic control only. Move the second private layer across the two
// exchanges while holding both workgroup sizes and the snapshot fixed.
// Recompute the interval starts, never reorder the mathematical layers.
if(control==='order'){
    const controls={}
    for(const mask of [1,2,3,4]){
        const {steps}=plans['mask'+mask+'@exposed']
        const exchanges=steps.filter(s=>s.width===7)
        assert.deepEqual(steps.filter(s=>s.width!==7).map(s=>s.width),[1,1])
        assert.equal(exchanges.length,2)
        for(const position of [1,2,3]){
            const order=exchanges.slice()
            order.unshift(steps[0])
            order.splice(position,0,steps[0])
            let offset=0
            const passes=order.map(({width,groups,tiles},i)=>{
                const start=offset
                offset+=width
                return {width,groups,tiles,start,publish:i===0?1:i===3?2:0}
            })
            controls['mask'+mask+'pos'+position+'@exposed']={steps:passes}
        }
    }
    plans=controls
}else assert.equal(control,undefined)
const sources=Object.fromEntries(['b65536','cached','cached2','cached4'].map(k=>[k,read(k+'.wgsl').toString()]))
const hashes=Object.fromEntries(Object.entries({...sources,wasm}).map(([name,bytes])=>
    [name,createHash('sha256').update(bytes).digest('hex')]))
if(mode==='json')console.log(JSON.stringify({plans,hashes}))
else {
    const names=Object.keys(plans)
    if(mode==='reverse')names.reverse()
    console.log(`async()=>{
${readFileSync(new URL('check.js',import.meta.url),'utf8')}
const sources=${JSON.stringify(sources)}
const runs=Object.fromEntries(${JSON.stringify(names)}.map(name=>[name,sources.b65536]))
const result=await check(runs,65536,30,false,true,null,{...sources,plans:${JSON.stringify(plans)}})
return {...result,hashes:${JSON.stringify(hashes)}}
}`)
}
