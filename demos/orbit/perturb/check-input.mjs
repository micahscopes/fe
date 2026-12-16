// Replay real Wasm through generated subscriptions. The grid and logarithm
// oracle below uses independent browser-number arithmetic.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {animationBinding} from '../../webidl-catalog/animation.mjs'
import {inputBinding} from '../../webidl-catalog/input.mjs'
const dir=process.argv[2]
const bytes=readFileSync(join(dir,'orbit_camera.wasm'))
const manifest=JSON.parse(readFileSync(join(dir,'orbit_camera.manifest.json')))
const stale=structuredClone(manifest)
const fields=stale.exports.find(e=>e.name==='orbit_input').params
;[fields[3],fields[4]]=[fields[4],fields[3]]
assert.throws(()=>inputBinding(stale))
const {animationPort,subscribeInput,inputWords}=new Function(animationBinding(bytes,manifest)+'\n'+
    inputBinding(manifest)+';return {animationPort,subscribeInput,inputWords}')()
const clock=animationPort({},()=>camera,()=>1n)
const {instance:{exports:camera}}=await WebAssembly.instantiate(bytes,{env:{
    ...clock.imports,__fe_revert(){throw Error('camera trap')},
}})
const subscriptions=new Map(),commands=[],captures=[]
let refuse='',prevented=0
const box={left:12.5,top:8.25,width:896,height:640}
const target={
    getBoundingClientRect(){return box},
    addEventListener(type,callback,options){
        if(type===refuse)throw Error('registration failed')
        if(type==='wheel')assert.equal(options.passive,false)
        assert(!subscriptions.has(type))
        subscriptions.set(type,callback)
    },
    removeEventListener(type,callback){
        assert.equal(subscriptions.get(type),callback)
        subscriptions.delete(type)
    },
    setPointerCapture(id){
        if(refuse==='capture')throw Error('capture failed')
        captures.push(id)
    },
}
const open=()=>subscribeInput(target,camera,clock.record,()=>[448,320],(...args)=>commands.push(args),inputWords)
refuse='pointerup'
assert.throws(open,/registration failed/)
assert.equal(subscriptions.size,0)
refuse='capture'
const close=open()
assert.equal(subscriptions.size,6)
function pointer(type,pointerId,x,y,button=0){
    subscriptions.get(type)({pointerId,button,clientX:x+box.left,clientY:y+box.top})
}
const down=(...args)=>pointer('pointerdown',...args)
const up=(...args)=>pointer('pointerup',...args)
const wheel=(timeStamp,deltaY)=>subscriptions.get('wheel')({
    timeStamp,deltaY,clientX:box.left+12,clientY:box.top+18,preventDefault(){prevented++}
})
assert.throws(()=>down(1,1,1),/capture failed/)
refuse=''
up(1,1,1)
down(2,1,1,2)
assert.deepEqual(commands,[])
assert.deepEqual(captures,[])
down(-1,8,12)
wheel(0,-1)
up(-1,11,15)
assert.deepEqual(commands.pop(),[4,6*448+4])
down(0,8,12)
pointer('pointermove',0,4,11)
assert.deepEqual(commands.pop(),[2,...[8,12,-4,-1,1].map(n=>n*2**20)])
up(0,11,16)
assert.deepEqual(commands.pop(),[5,6*448+4,8*448+5,0])
down(9,8,8)
down(11,12,8)
down(19,13,8)
up(19,13,8)
up(11,16,8)
up(9,8,8)
assert.deepEqual(commands.pop(),[5,4*448+5,4*448+6,1])
assert.deepEqual(captures,[-1,0,9,11])
for(const cancel of ['pointercancel','lostpointercapture']){
    down(3,0,0)
    pointer(cancel,3,0,0)
    up(3,0,0)
    assert.deepEqual(commands.pop(),[3])
}
for(const pair of [[0,0],[0,-1],[139.99,1],[140,1],[120,1]])wheel(...pair)
assert.equal(prevented,6)
assert.deepEqual(commands.splice(0),[[5,4038,4038,1],[5,4038,4038,-1]])
let seed=831
const rand=n=>((seed=Math.imul(seed,1664525)+1013904223>>>0)%n)
const index=(x,y)=>Math.max(0,Math.min(319,Math.floor(y/2)))*448+
    Math.max(0,Math.min(447,Math.floor(x/2)))
for(let i=0;i<500;i++){
    const x=rand(1100)-100,y=rand(840)-100,u=rand(1100)-100,v=rand(840)-100
    down(1,x,y)
    if(i%2){
        down(2,u,v)
        const a=rand(1100)-100,b=rand(840)-100
        up(1,a,b)
        const before=Math.max(1,Math.hypot(u-x,v-y))
        const after=Math.max(1,Math.hypot(u-a,v-b))
        assert.deepEqual(commands.pop(),[5,index((x+u)/2,(y+v)/2),index((a+u)/2,(b+v)/2),
            Math.round(Math.log2(after/before))||0])
    }else{
        up(1,u,v)
        assert.deepEqual(commands.pop(),Math.hypot(u-x,v-y)<5?[4,index(x,y)]:[5,index(x,y),index(u,v),0])
    }
}
const late=subscriptions.get('wheel')
close()
close()
late({})
assert.equal(subscriptions.size,0)
assert.deepEqual(commands,[])

// A tiny nonzero delta still has a direction. Negative zero has none.
const stop=open()
wheel(0,-0)
wheel(0,-Number.MIN_VALUE)
assert.deepEqual(commands.splice(0),[[5,4038,4038,1]])
stop()
console.log('Passed 500 seeded gesture comparisons, wheel boundaries, failed registration and capture, cancellation and teardown')
