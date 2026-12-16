// Replay the page controller and real Fe Wasm with deterministic browser and GPU observations.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {animationBinding} from '../../webidl-catalog/animation.mjs'
import {inputBinding} from '../../webidl-catalog/input.mjs'

const dir=process.argv[2]
const bytes=readFileSync(join(dir,'orbit_camera.wasm'))
const manifest=JSON.parse(readFileSync(join(dir,'orbit_camera.manifest.json')))
const {animationPort,subscribeInput,inputWords}=new Function(
    animationBinding(bytes,manifest)+'\n'+inputBinding(manifest)+
    '\nreturn {animationPort,subscribeInput,inputWords}')()
const source=readFileSync(new URL('./controls.js',import.meta.url),'utf8')
const initial=[448,320,128,8,0,0,0xc0000000,0x80000000,0,0,0,0]
const params=href=>new URLSearchParams(new URL(href).hash.slice(1))
const exactView=href=>params(href).get('orbit')?.slice(3).match(/.{8}/g).map(word=>parseInt(word,16))
const tick=()=>new Promise(resolve=>setImmediate(resolve))

async function open(url='https://example.test/orbit?theme=dark#keep=yes'){
    let index=0,urlNow=new URL(url),busy=false,width=448,resize,failWrite=false
    let bandGate,finalGate,painted=0,captured=0
    const entries=[{url:urlNow.href,state:{keep:23}}],log=[],events=new Map(),pops=new Set()
    const canvas={
        style:{},getContext:()=>({putImageData(){painted++}}),
        setAttribute(_,value){busy=value==='true'},
        getBoundingClientRect:()=>({width,height:320,left:0,top:0}),
        addEventListener(name,fn){events.set(name,fn)},
        removeEventListener(name,fn){assert.equal(events.get(name),fn);events.delete(name)},
        setPointerCapture(){captured++},
    }
    const window={
        addEventListener(name,fn){assert.equal(name,'popstate');pops.add(fn)},
        removeEventListener(name,fn){assert.equal(name,'popstate');pops.delete(fn)},
    }
    function goto(destination){
        if(!entries[destination])return
        queueMicrotask(()=>{
            index=destination
            urlNow=new URL(entries[index].url)
            for(const fn of pops)fn({state:entries[index].state})
        })
    }
    function write(push,state,_,address){
        if(failWrite){failWrite=false;throw Error('Browser denied history write')}
        assert.equal(address.pathname,urlNow.pathname)
        assert.equal(address.search,urlNow.search)
        assert.equal(params(address).get('keep'),'yes')
        if(push){entries.splice(index+1);index++}
        urlNow=new URL(address)
        entries[index]={url:urlNow.href,state}
        log.push({push,painted,view:exactView(address)})
    }
    const history={
        get state(){return entries[index].state},
        pushState:write.bind(null,true),replaceState:write.bind(null,false),
        back:()=>goto(index-1),forward:()=>goto(index+1),
    }
    const clock=animationPort(window,()=>camera,()=>page.epoch())
    clock.sequence=()=>{
        let tick=0
        return async()=>({time:BigInt(tick*160),progress:tick++?255:0})
    }
    const {instance:{exports:camera}}=await WebAssembly.instantiate(bytes,{env:{
        ...clock.imports,__fe_revert(){throw Error('Unexpected camera trap')},
    }})
    const host={
        camera,clock,canvas,window,history,initial,inputWords,subscribeInput,
        location:{get href(){return urlNow.href},get hash(){return urlNow.hash}},
        back:{},reset:{},output:{},devicePixelRatio:1,matchMedia:()=>({matches:false}),
        getComputedStyle:()=>({width:width+'px'}),
        ResizeObserver:class {
            constructor(fn){resize=fn}
            observe(){}
            disconnect(){resize=undefined}
        },
        ImageData:class{},
        orbit:{
            level:(_,target)=>target>448?1:0,
            band(view,level){return [view[0]<<level,view[1]<<level]},
            async submit([width,height],epoch,first){
                const gate=bandGate
                bandGate=undefined
                if(gate)await gate.promise
                if(width>448&&finalGate){
                    const endpoint=finalGate
                    finalGate=undefined
                    endpoint.open()
                    await endpoint.promise
                }
                return {width,height,epoch,first,colours:new Uint32Array(width*height)}
            },
            move(view,_,__,step){
                const next=[...view]
                next[3]+=step
                next[4]=0xff123400+next[3]
                next[11]=0x80000001
                return next
            },
            focus:()=>{throw Error('Unexpected pointer focus after navigation')},
            close(){},
        },
    }
    const page=new Function(...Object.keys(host),source+
        '\nreturn {requestFrame,close,current,epoch:()=>revision}')(...Object.values(host))
    function hold(){
        let release
        const promise=new Promise(resolve=>release=resolve)
        return {promise,release}
    }
    function wheel(timeStamp){
        events.get('wheel')({timeStamp,deltaY:-1,clientX:0,clientY:0,preventDefault(){}})
    }
    function pointer(name){
        events.get(name)({pointerId:9,button:0,clientX:0,clientY:0,timeStamp:20})
    }
    async function ready(){
        await tick()
        for(let i=0;i<100&&busy;i++)await tick()
        assert.equal(busy,false)
    }
    await page.requestFrame()
    return {page,host,entries,log,wheel,pointer,ready,pops,events,
        get painted(){return painted},get captured(){return captured},
        get href(){return urlNow.href},
        holdBand(){bandGate=hold();return bandGate},
        holdFinal(){
            const gate=hold(),seen=hold()
            finalGate={...gate,open:seen.release}
            return {seen:seen.promise,release:gate.release}
        },
        width(next){width=next;resize()},
        denyWrite(){failWrite=true},
    }
}

const app=await open()
assert.equal(app.host.back.disabled,true)
assert.equal(app.host.reset.disabled,true)
const obsolete=app.holdBand()
app.wheel(0)
app.wheel(150)
assert.equal(app.log.length,0)
assert.equal(app.painted,1,'superseded frame has not painted')
obsolete.release()
await app.ready()
assert.equal(app.entries.length,2)
assert.deepEqual(app.log,[{push:true,painted:2,view:app.page.current()}])
assert.equal(app.log[0].view[3],10)

app.wheel(349)
await app.ready()
assert.equal(app.entries.length,2)
assert.equal(app.log.at(-1).push,false)
const earlier=app.page.current(),earlierUrl=app.href
app.wheel(549)
await app.ready()
assert.equal(app.entries.length,3)
assert.equal(app.log.at(-1).push,true)
const later=app.page.current(),laterUrl=app.href
assert.equal(app.host.history.state.keep,23)

const abandoned=app.holdBand()
app.wheel(750)
app.pointer('pointerdown')
assert.equal(app.captured,1)
app.host.back.onclick()
await tick()
assert.deepEqual(app.page.current(),earlier)
const replayEpoch=app.page.epoch()
app.pointer('pointerup')
assert.equal(app.page.epoch(),replayEpoch,'navigation discarded the old contact snapshot')
abandoned.release()
await app.ready()
assert.equal(app.href,earlierUrl)
assert.equal(app.log.length,3,'Back does not echo a history write')
app.host.history.forward()
await app.ready()
assert.deepEqual(app.page.current(),later)
assert.equal(app.href,laterUrl)
assert.equal(app.log.length,3,'Forward does not echo a history write')

const delayed=app.holdBand()
app.wheel(1000)
const beforeResize=app.page.epoch()
const endpoint=app.holdFinal()
app.width(449)
assert.equal(app.page.epoch(),beforeResize+1n)
delayed.release()
await endpoint.seen
assert.equal(app.log.length,3,'coarse paints leave history alone')
endpoint.release()
await app.ready()
assert.equal(app.log.length,4)
assert.equal(app.log.at(-1).push,true,'Back and Forward closed the earlier wheel burst')

app.denyWrite()
app.wheel(1200)
await app.ready()
assert.equal(app.log.length,4)
app.wheel(1350)
await app.ready()
assert.equal(app.log.at(-1).push,true,'failed writes never acknowledge the first push')
assert.deepEqual(exactView(app.href),app.page.current())
const saved=app.page.current()
const savedUrl=app.href
app.page.close()
assert.equal(app.events.size,0)
assert.equal(app.pops.size,0)

const reloaded=await open(savedUrl)
assert.deepEqual(reloaded.page.current(),saved)
assert.equal(reloaded.log.length,0)
reloaded.page.close()
const invalid=await open('https://example.test/orbit?theme=dark#keep=yes&orbit=v1.'+'f'.repeat(96))
assert.deepEqual(invalid.page.current(),initial)
assert.equal(invalid.log.length,0)
invalid.page.close()
console.log('History replay passed exact reload, Back and Forward, wheel bursts, resize, final publication and failure controls.')

// The browser can deliver pointerup long before the next GPU completion.
// Include a non-dyadic pinch to distinguish the gesture from its snapped grid.
for(const end of [335,305]){
    const pinch=await open()
    const gate=pinch.holdBand(),before=pinch.painted
    const send=(name,pointerId,clientX)=>pinch.events.get(name)({
        pointerId,button:0,clientX,clientY:95,timeStamp:20,
    })
    send('pointerdown',1,135)
    send('pointerdown',2,235)
    send('pointermove',2,end)
    const pose=pinch.host.canvas.style.transform.trim()
    assert.match(pose,/scale\(1\.|scale\(2\)/)
    send('pointerup',2,end)
    await tick()
    assert.equal(pinch.painted,before)
    assert.equal(pinch.host.canvas.style.transform.trim(),pose)
    gate.release()
    await pinch.ready()
    assert.ok(pinch.painted>before)
    assert.equal(pinch.host.canvas.style.transform,'')
    pinch.page.close()
}
