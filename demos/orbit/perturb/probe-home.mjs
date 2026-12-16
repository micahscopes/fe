// Compare the opening view with interval iteration. Decode the entire
// camera expansion as a dyadic, rounding only at the old Q96 boundary.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
const module=async name=>{
    const packet=[]
    const {instance:{exports:api}}=await WebAssembly.instantiate(readFileSync(join(process.argv[2],name+'.wasm')),
        {env:{sys_wasm_log_u64:x=>packet.push(Number(x)),receive_input:()=>0,__fe_revert(){throw Error('revert')}}})
    return {api,packet}
}
const {api:camera,packet}=await module('orbit_camera')
const {api:reference}=await module('perturb_reference')
camera.orbit_explorer_home()
const budget=camera.orbit_explorer_steps(packet[8])
const bits=1024n,unit=1n<<bits
function decode(word){
    const field=word>>>23&255
    assert.ok(field>0&&field<255)
    const magnitude=BigInt(0x800000|(word&0x7fffff))<<(bits+BigInt(field)-150n)
    return word>>>31?-magnitude:magnitude
}
const sum=xs=>xs.reduce((a,b)=>a+b,0n)
const re=sum(packet.slice(0,4).map(decode)),im=sum(packet.slice(4,8).map(decode)),zoom=decode(packet[8])
const product=([a,b],[c,d])=>{
    const products=[a*c,a*d,b*c,b*d]
    return [products.reduce((x,y)=>x<y?x:y)>>bits,(products.reduce((x,y)=>x>y?x:y)+unit-1n)>>bits]
}
function escape(x,y){
    let r=[0n,0n],i=[0n,0n]
    for(let step=1;step<=budget;step++){
        const rr=product(r,r),ii=product(i,i),ri=product(r,i)
        r=[rr[0]-ii[1]+x,rr[1]-ii[0]+x]
        i=[2n*ri[0]+y,2n*ri[1]+y]
        const u=product(r,r),v=product(i,i)
        if(u[0]+v[0]>4n*unit)return step
        if(u[1]+v[1]>4n*unit)return null
    }
    return 0
}
const round=x=>((x+(unit>>97n))>>(bits-96n))<<(bits-96n)
function component(x){
    const n=(x<0n?-x:x)>>(bits-96n)
    const words=Array.from({length:4},(_,j)=>Number((n>>BigInt(j*32))&0xffffffffn))
    if(x<0n)words[3]+=0x80000000
    return words
}
assert.equal(budget,1856)
const expected=[0,1487,0,0,1286,994,0,1677,1126]
let unresolved=0,certain=0,changed=0,deepMatches=0
for(const y of [-1,0,1])for(const x of [-1,0,1]){
    const a=re+BigInt(x)*zoom/2n,b=im+BigInt(y)*zoom/2n
    const original=escape(a,b),represented=escape(round(a),round(b))
    assert.equal(original,expected[(y+1)*3+x+1])
    assert.equal(represented,original)
    if(reference.orbit_deep_sample){
        const start=performance.now()
        const deep=reference.orbit_deep_sample(budget,...component(round(a)),...component(round(b)))>>>0
        console.log({x,y,deep,ms:performance.now()-start})
        if(deep===original)deepMatches++
        else assert.equal(deep,0xffffffff)
    }
    const result=reference.orbit_retry(1,1,budget,96,...component(round(a)),...component(round(b)),0)>>>0
    if(result===0xffffffff)unresolved++
    else if(represented!==null){assert.equal(result,represented);certain++}
    if(original!==represented)changed++
    console.log({x,y,original,represented,result})
}
console.log({budget,unresolved,certain,changed,deepMatches})
assert.equal(deepMatches,9)
