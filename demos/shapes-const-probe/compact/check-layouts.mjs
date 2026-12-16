// Emit a self-contained browser probe or the identical launch data for
// independent enumeration. All cuts and tile counts come from Fe.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
import {calibrated} from './snapshot-profile.mjs'
const [dir,mode,control]=process.argv.slice(2)
assert.ok(['json','forward','reverse'].includes(mode)||(mode==='verify'&&control==='calibrated'))
const read=name=>readFileSync(join(dir,name))
const wasm=read('shapes_const_compact.wasm')
let words=[]
const {instance:{exports:fe}}=await WebAssembly.instantiate(wasm,{env:{receive_input(){throw Error('Unexpected input vector')},
    __fe_revert(){throw Error('Fe trap')},sys_wasm_log_u64:x=>words.push(Number(x))
}})
let plans={}
const masks=[1,2,3,4,7]
function decode(count,visible,mask,literal=false){
    assert.ok(count>0&&count<=16&&words.length===2+4*count)
    const [cost,word]=words
    const steps=[]
    let covered=0, packed=0
    for(let i=0;i<count;i++){
        const [start,width,groups,publish]=words.slice(2+4*i,6+4*i)
        assert.equal(start,covered)
        assert.ok([1,2,4,7].includes(width))
        const tiles=width===7?512/groups:0
        if(tiles)assert.ok([1,2,4].includes(tiles)&&(mask&tiles))
        else assert.equal(groups,1024/(1<<width))
        if(!i&&visible)assert.equal(width,1)
        assert.equal(publish,i===count-1?2:!i&&visible?1:0)
        packed|=literal?width<<(3*i):(width===7?3:width)<<(2*i)
        steps.push({start,width,groups,publish,tiles})
        covered+=width
    }
    assert.equal(covered,16)
    assert.equal(packed>>>0,word)
    return {cost,word,steps}
}
for(const visible of [0,1])for(const [index,mask] of masks.entries()){
    words=[]
    plans['mask'+mask+'@'+(visible?'exposed':'measured')]=decode(fe.tile_launches(index,visible),visible,mask)
}
for(const args of [[5,0],[0,2],[-1,0]]){
    words=[]
    assert.equal(fe.tile_launches(...args),0)
    assert.deepEqual(words,[])
}
const sources=Object.fromEntries(['b65536','cached','cached2','cached4'].map(k=>[k,read(k+'.wgsl').toString()]))
const hashes=Object.fromEntries(Object.entries({...sources,wasm}).map(([name,bytes])=>
    [name,createHash('sha256').update(bytes).digest('hex')]))
const trained=control==='calibrated'
if(control==='order'||control==='frontier'||trained){
    const all=new Map()
    for(let i=0;i<36;i++){
        words=[]
        const plan=decode(fe.snapshot_launches(i),1,7,true)
        assert.equal(plan.steps.length,4)
        const key=plan.steps.map(s=>s.tiles).join(',')
        assert.ok(!all.has(key))
        all.set(key,plan)
    }
    for(const index of [-1,36]){
        words=[]
        assert.equal(fe.snapshot_launches(index),0)
        assert.deepEqual(words,[])
    }
    const controls={}
    if(control==='order'){
        // Replay the original twelve controls from Fe's larger set.
        for(const mask of [1,2,3,4]){
            const pair=plans['mask'+mask+'@exposed'].steps.filter(s=>s.tiles).map(s=>s.tiles)
            for(const position of [1,2,3]){
                const key=[0,...pair]
                key.splice(position,0,0)
                const plan=all.get(key.join(','))
                assert.ok(plan)
                controls['mask'+mask+'pos'+position+'@exposed']={steps:plan.steps}
            }
        }
    }else for(const [key,plan] of all)controls['tiles'+key+'@exposed']=plan
    if(trained){
        const profile=JSON.parse(readFileSync(new URL('snapshot-profile.json',import.meta.url)))
        const frontier=[...all.values()]
        plans=calibrated(profile,hashes,frontier,fe)
        if(mode==='verify'){
            for(const change of [
                p=>p.rows.pop(), p=>p.rows[0].spanNs.pop(), p=>p.rows[0].spanNs.fill(0),
                p=>p.rows[0].spanNs.fill(1), p=>p.rows.reverse(), p=>p.architecture='other',
                p=>p.resident=false, p=>p.n=16,
            ]){
                const copy=structuredClone(profile)
                change(copy)
                assert.throws(()=>calibrated(copy,hashes,frontier,fe),assert.AssertionError)
            }
            for(const name of Object.keys(profile.hashes)){
                const stale={...hashes,[name]:'changed'}
                assert.throws(()=>calibrated(profile,stale,frontier,fe),/Remeasure/)
            }
            const changed=structuredClone(frontier)
            changed[0].steps[1].tiles=2
            assert.throws(()=>calibrated(profile,hashes,changed,fe),/physical cover/)
            console.log('Snapshot calibration verified, 13 mutations refused')
            process.exit(0)
        }
    }else plans=controls
}else assert.equal(control,undefined)
if(mode==='json')console.log(JSON.stringify({plans,hashes}))
else {
    const names=Object.keys(plans)
    if(mode==='reverse')names.reverse()
    console.log(`async()=>{
${readFileSync(new URL('check.js',import.meta.url),'utf8')}
const sources=${JSON.stringify(sources)}
const runs=Object.fromEntries(${JSON.stringify(names)}.map(name=>[name,sources.b65536]))
const result=await check(runs,65536,30,false,true,null,{...sources,calibrated:${trained},plans:${JSON.stringify(plans)}})
return {...result,hashes:${JSON.stringify(hashes)}}
}`)
}
