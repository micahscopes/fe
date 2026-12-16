// Black-box camera replay through the generated subscriptions. The
// oracle uses exact Q96 BigInts and a separate rational zoom calculation.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {animationBinding} from '../../webidl-catalog/animation.mjs'
import {deepInputBinding} from '../../webidl-catalog/input.mjs'
import {home,component,round} from './home-oracle.mjs'
const dir=process.argv[2]
const bytes=readFileSync(join(dir,'orbit_camera.wasm'))
const manifest=JSON.parse(readFileSync(join(dir,'orbit_camera.manifest.json')))
const {animationPort,subscribeDeep}=new Function(animationBinding(bytes,manifest)+'\n'+
    deepInputBinding(manifest)+';return {animationPort,subscribeDeep}')()
const clock=animationPort({},()=>camera,()=>1n)
const {instance:{exports:camera}}=await WebAssembly.instantiate(bytes,{env:{
    ...clock.imports,__fe_revert(){throw Error('camera trap')},
}})
const {budget,re,im,zoomBits}=await home(dir)
const preset=[budget,zoomBits,...component(round(re)),...component(round(im))]
let view=preset,actions=0
const entries=new Map(),captures=[],delays=[]
const close=subscribeDeep({
    addEventListener(name,fn){entries.set(name,fn)},
    removeEventListener(name){entries.delete(name)},
    getBoundingClientRect(){return {left:0,top:0,width:512,height:512}},
    setPointerCapture(id){captures.push(id)}
},camera,clock.record,()=>view,next=>{view=next;actions++},delay=>delays.push(delay))
const point=(type,id,x,y)=>entries.get('pointer'+type)({pointerId:id,button:0,clientX:x,clientY:y})
function coordinate(v,k){
    const [a,b,c,d]=v.slice(k,k+4).map(BigInt)
    return (a+(b<<32n)+(c<<64n)+((d&0x7fffffffn)<<96n))*(d>>31n?-1n:1n)
}
const span=v=>BigInt((v[1]&0x7fffff)|0x800000)<<BigInt((v[1]>>>23)-54)
const plane=(v,x,y)=>[coordinate(v,2)+BigInt(x-256)*span(v)/256n,coordinate(v,6)+BigInt(256-y)*span(v)/256n]
const wheel=(deltaY,deltaMode=0)=>entries.get('wheel')({deltaY,deltaMode,clientX:400,clientY:129,preventDefault(){}})
const float=bits=>new Float32Array(Uint32Array.of(bits).buffer)[0]
for(const mode of [0,1,2])for(const delta of [-5000,-119,-1,-.25,0,.25,1,119,5000]){
    view=preset
    wheel(delta,mode)
    const t=Math.max(-.45,Math.min(.45,delta*[1,16,512][mode]/1500))
    assert.equal(float(view[1]),Math.fround(float(zoomBits)*(1+t)/(1-t)))
    assert.deepEqual(plane(view,400,129),plane(preset,400,129))
    assert.equal(view[0],camera.orbit_explorer_steps(view[1]))
}
view=preset
point('down',1,112,70)
point('move',1,222,125)
point('up',1,235,164)
assert.deepEqual(plane(view,235,164),plane(preset,112,70))
point('down',1,235,164)
point('up',1,112,70)
assert.deepEqual(view,preset)
point('down',1,128,256)
point('down',2,256,256)
point('move',2,384,256)
assert.equal(float(view[1]),float(zoomBits)/2)
assert.deepEqual(plane(view,256,256),plane(preset,192,256))
const pinched=view
point('up',1,128,256)
point('move',2,444,276)
point('up',2,444,276)
assert.deepEqual(delays.slice(-6),[120,120,120,120,120,0])
assert.deepEqual(plane(view,444,276),plane(pinched,384,256))
view=preset
point('down',1,98,64)
point('up',1,98,64)
assert.deepEqual(plane(view,98,64),plane(preset,98,64))
assert.equal(float(view[1]),float(zoomBits)/2)
point('down',4,10,10)
point('cancel',4,10,10)
const before=actions
point('up',4,10,10)
assert.equal(actions,before)
for(let j=0;j<100;j++)wheel(-999)
assert.equal(view[1],0x20800000)
for(let j=0;j<100;j++)wheel(999)
assert.equal(float(view[1]),3)
assert.equal(delays.at(-1),70)
const restore=words=>clock.record(10,()=>camera.orbit_explorer_restore(...words)).map(Number)
assert.deepEqual(restore([0,0,...preset]),preset)
const centre=[0,0,0xc0000000,0x80000000,0,0,0,0]
for(let exponent=8;exponent<=96;exponent++){
    const restored=restore([448,320,128,exponent,...centre])
    assert.equal(float(restored[1]),Math.max(2**-62,448*2**-exponent))
    assert.deepEqual(restored.slice(2),centre)
}
assert.deepEqual(restore([448,320,128,97,...centre]),[])
assert.deepEqual(restore([0,0,256,0x7f800000,...centre]),[])
assert.deepEqual(restore([0,0,256,0x40400000,0,0,0,99,0,0,0,0]),[])
close()
assert.equal(entries.size,0)
console.log({actions,captures,wheelCases:27})
