import {subscribeEvents} from './subscriptions.mjs'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'

// The Fe reducer owns the gesture. Only commit a capture's snapshot after
// the browser accepts it. Ignore queued callbacks after listener removal.
function subscribeInput(target,camera,record,grid,accept,words,acceptWheel){
    const h=inputHost
    const buffer=new DataView(new ArrayBuffer(8))
    function bits(value){
        if(!Number.isFinite(value))throw Error('Nonfinite input')
        buffer.setFloat64(0,value)
        return buffer.getBigUint64(0)
    }
    let state=Array(words).fill(0n)
    const names=['pointerdown','pointermove','pointerup','pointercancel','lostpointercapture','wheel']
    const plan=record(3*names.length,()=>camera.orbit_listeners()).map(Number)
    if(plan.length!==3*names.length)throw Error('Missing input subscriptions')
    const close=subscribeEvents(h.addEventListener,h.removeEventListener,plan,[target],names,
        {wheel:h.AddEventListenerOptions(false)},(kind,event,name)=>{
            const wheel=name==='wheel'
            if(wheel)h.preventDefault(event)
            const e=wheel?h.WheelEvent(event):h.PointerEvent(event)
            const rect=h.DOMRect(h.getBoundingClientRect(target))
            const [w,height]=grid()
            const stamp=bits(e.timeStamp??0)
            const packet=record(words+6,()=>camera.orbit_input(
                kind,BigInt(e.pointerId??0),e.button===0,bits(e.clientX),bits(e.clientY),
                bits(e.deltaY??0),stamp,bits(rect.left),bits(rect.top),
                bits(rect.width),bits(rect.height),w,height,...state))
            const [tag,...args]=packet.slice(words).map(Number)
            if([0,0,5,0,1,3][tag]!==args.length)throw Error('Invalid gesture action')
            if(tag===1)h.setPointerCapture(target,e.pointerId)
            state=packet.slice(0,words)
            if(wheel&&tag===5&&acceptWheel)acceptWheel(stamp,...args)
            else if(tag>=2)accept(tag,...args)
        })
    close.reset=()=>{state=Array(words).fill(0n)}
    return close
}

// The caller verifies the camera module digest together with the clock.
export function inputBinding(manifest){
    assert.deepEqual(manifest.exports.filter(e=>e.name==='orbit_listeners'),
        [{name:'orbit_listeners',kind:'function',params:[],result:null}])
    const entries=manifest.exports.filter(e=>e.name==='orbit_input')
    assert.equal(entries.length,1)
    const fields=[['kind','u32'],['id','u64'],['primary','bool'],
        ...['x','y','delta','time','left','top','width','height'].map(name=>[name,'u64']),
        ['w','u32'],['h','u32']]
    const words=entries[0].params.length-fields.length
    assert(words>0)
    for(let i=0;i<words;i++)fields.push(['s'+i,'u64'])
    const params=fields.map(([name,type])=>({name,type,wasm:[type==='u64'?'i64':'i32']}))
    assert.deepEqual(entries[0],{name:'orbit_input',kind:'function',params,result:null})
    return readFileSync(new URL('input-host.js',import.meta.url),'utf8')+'\n'+subscribeEvents+'\n'+subscribeInput+
        '\nconst inputWords='+words+'\n'
}

// Unlike the discrete grid, this camera consumes the original wheel
// units and returns a Q96 view plus the old image's placement.
function subscribeDeep(target,camera,record,view,accept,schedule=()=>{}){
    const h=inputHost
    const buffer=new DataView(new ArrayBuffer(8))
    function bits(x){
        if(!Number.isFinite(x))throw Error('Nonfinite input')
        buffer.setFloat64(0,x)
        return buffer.getBigUint64(0)
    }
    let state=Array(18).fill(0n)
    const names=['pointerdown','pointermove','pointerup','pointercancel','lostpointercapture','wheel']
    const plan=record(3*names.length,()=>camera.orbit_listeners()).map(Number)
    if(plan.length!==3*names.length)throw Error('Missing deep subscriptions')
    const close=subscribeEvents(h.addEventListener,h.removeEventListener,plan,[target],names,
        {wheel:h.AddEventListenerOptions(false)},(kind,event,name)=>{
            const wheel=name==='wheel'
            if(wheel)h.preventDefault(event)
            const e=wheel?h.WheelEvent(event):h.PointerEvent(event)
            const r=h.DOMRect(h.getBoundingClientRect(target))
            let delay
            const packet=record(32,()=>delay=camera.orbit_deep_input(kind,BigInt(e.pointerId??0),e.button===0,
                bits(e.clientX),bits(e.clientY),bits(e.deltaY??0),e.deltaMode??0,
                bits(r.left),bits(r.top),bits(r.width),bits(r.height),...view().slice(1),...state))
            const [tag,...args]=packet.slice(18).map(Number)
            if([0,0,13][tag]!==args.length)throw Error('Invalid deep camera reply')
            if(tag===1)h.setPointerCapture(target,e.pointerId)
            state=packet.slice(0,18)
            if(tag===2)accept(args.slice(0,10),...args.slice(10))
            schedule(delay)
        })
    close.reset=()=>{state=Array(18).fill(0n)}
    return close
}

export function deepInputBinding(manifest){
    const fields=[['kind','u32'],['id','u64'],['primary','bool'],['x','u64'],['y','u64'],
        ['delta','u64'],['mode','u32'],...['left','top','width','height'].map(n=>[n,'u64']),
        ...['zoom',...'abcdefgh'].map(n=>[n,'u32']),...Array.from({length:18},(_,i)=>['s'+i,'u64'])]
    const params=fields.map(([name,type])=>({name,type,wasm:[type==='u64'?'i64':'i32']}))
    assert.deepEqual(manifest.exports.filter(e=>e.name==='orbit_deep_input'),
        [{name:'orbit_deep_input',kind:'function',params,result:{type:'u32',wasm:['i32']}}])
    assert.deepEqual(manifest.exports.filter(e=>e.name==='orbit_listeners'),
        [{name:'orbit_listeners',kind:'function',params:[],result:null}])
    return readFileSync(new URL('input-host.js',import.meta.url),'utf8')+'\n'+subscribeEvents+'\n'+subscribeDeep+'\n'
}
