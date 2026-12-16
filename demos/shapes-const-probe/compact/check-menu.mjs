// Check the Fe actor against an independent set and a single device lease.
// Arguments are the Wasm and tracePreview JSON from the same export.
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
const [file,trace]=process.argv.slice(2)
const {setup}=JSON.parse(readFileSync(trace))
const profiles=Object.values(setup)
const words=[]
const {instance:{exports:fe}}=await WebAssembly.instantiate(readFileSync(file),{env:{
    receive_input(){throw Error('unexpected upload')},__fe_revert(){throw Error('trap')},
    sys_wasm_log_u64:x=>words.push(Number(x))
}})
const empty=[0,0,0,0]
let checks=0
function call(state,op,record,ticket,expected){
    words.length=0
    const got=fe.explorer_menu(...state,op,record?.command??0,record?.schedule??0,ticket)
    assert.equal(got,expected)
    assert.equal(words.length,got===0?0:got===3||got===4?6:4)
    checks++
    return words.slice()
}
const raw=p=>({command:p.command})
const wrong=p=>({...p,schedule:p.schedule^1})
const masks=new Set()
for(const p of profiles){
    const state=call(empty,0,p,0,1)
    assert.equal(state[0]&(state[0]-1),0)
    assert.ok(state[0])
    masks.add(state[0])
    call(state,0,p,0,0)
    call(empty,0,wrong(p),0,0)
    call(state,5,wrong(p),0,0)
    call(state,5,p,1,0)
    const queued=call(empty,1,raw(p),0,2)
    call([0,queued[1],0,0xffffffff],2,null,0,0)
    const active=call(queued,2,null,0,3).slice(0,4)
    call(active,3,wrong(p),1,0)
    call(active,3,p,0,0)
    call(active,4,raw(p),2,0)
    call(active,4,p,1,0)
    for(const q of profiles)if(p!==q)call(active,3,q,1,0)
    const completed=call(active,3,p,1,4)
    call(completed.slice(0,4),3,p,1,0)
}
assert.equal(masks.size,10)
for(const malformed of [[1024,0,0,0],[0,3,0,0],[1,1,0,0],[1,0,1,1],[0,0,3,1],[0,0,1,0]])
    call(malformed,2,null,0,0)
for(const command of [0,0xffffffff,0xfffffffa])call(empty,1,{command},0,0)
let state=empty, active=null, wanted=null, serial=0,verified=new Set()
let seed=789
function random(n){
    seed=(Math.imul(seed,1664525)+1013904223)>>>0
    return Math.floor(seed/2**32*n)
}
const actions=[0,0,0,0,0,0]
for(let i=0;i<50000;i++){
    if(i%100===0){state=empty;active=wanted=null;serial=0;verified.clear()}
    const p=profiles[random(profiles.length)]
    let expected,record,op,ticket=0,chosen=null
    const roll=random(10)
    if(roll<5){
        op=roll<2?5:1
        record=op===5?p:raw(p)
        if(verified.has(p)){wanted=null;expected=4;chosen=p}
        else{expected=active||wanted?1:2;wanted=p}
    }else if(active&&roll>=7){
        const ok=random(3)!==0
        op=ok?3:4
        ticket=serial
        record=ok?active:raw(active)
        if(active!==wanted)expected=wanted?2:1
        else{
            if(ok){verified.add(active);chosen=active}
            wanted=null
            expected=ok?4:5
        }
        active=null
    }else{
        op=2
        if(active||!wanted)expected=1
        else{serial++;active=chosen=wanted;expected=3}
    }
    const result=call(state,op,record,ticket,expected)
    if(chosen)assert.deepEqual(result.slice(4),[chosen.command,chosen.schedule])
    state=result.slice(0,4)
    assert.equal(state[3],serial)
    assert.equal(!!state[1],!!wanted)
    assert.equal(!!state[2],!!active)
    assert.equal(state[0].toString(2).replaceAll('0','').length,verified.size)
    actions[expected]++
}
assert.ok(actions.slice(1).every(x=>x>0))
console.log({checks,actions})
