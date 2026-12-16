// Compare both radii and the resumed result with independent Q1024 orbits.
import assert from 'node:assert/strict'
import {home,load,component,round,escape} from './home-oracle.mjs'
const dir=process.argv[2]
const {api,packet}=await load(dir,'perturb_reference')
const {budget,re,im,zoom,zoomBits}=await home(dir)
const one=1n<<1024n, a=round(re), b=round(im)
const center=[...component(a),...component(b)]
const side=2048
const point=j=>BigInt(2*Math.floor(j*(side-1)/7)+1-side)
function word(i,signed=true){
    const [l,m,h,s]=packet.slice(i,i+4).map(BigInt)
    const n=(l+(m<<32n)+(h<<64n)+((signed?s&0x7fffffffn:s)<<96n))<<928n
    return signed&&s>>31n?-n:n
}
const sq=(x,y)=>x*x+y*y
const max=(x,y)=>x>y?x:y
const abs=x=>x<0n?-x:x
const reference=new Map()
let checked=0
function verify(power,orbitBits,slopeBits,order=1){
    const args=[side,budget,zoomBits-power*2**23,...center,orbitBits,slopeBits]
    packet.length=0
    const start=performance.now()
    const n=api.distance_plan(...args,order)
    const ms=performance.now()-start
    assert.ok(n>0 && n<=budget)
    assert.equal(packet.length,32)
    const [x,y,u,v]=[0,4,8,12].map(i=>word(i))
    const cr=word(24),ci=word(28)
    if(order===1)assert.equal(sq(cr,ci),0n)
    const e=word(16,false),f=word(20,false)
    assert.ok(e<<BigInt(orbitBits)<=one)
    assert.ok(f<<BigInt(slopeBits)<=max(abs(u),abs(v)))
    packet.length=0
    assert.equal(api.distance_batch(...args,0),0)
    assert.equal(packet.length,64)
    const direct=packet.slice()
    packet.length=0
    assert.equal(api.distance_batch(...args,order),n)
    assert.equal(packet.length,64)
    let retry=0,baseline=0,extra=0
    for(let j=0;j<64;j++){
        const span=zoom>>BigInt(power)
        const p=round(point(j%8)*span/BigInt(side)),q=round(-point(Math.floor(j/8))*span/BigInt(side))
        let r=0n,s=0n,dx=0n,dy=0n
        for(let k=0;k<n;k++){
            ;[dx,dy]=[one+((r*dx-s*dy)>>1023n),(r*dy+s*dx)>>1023n]
            ;[r,s]=[((r*r-s*s)>>1024n)+a+p,((r*s)>>1023n)+b+q]
            assert.ok(sq(r,s)<=4n*one*one)
        }
        const cp=cr*p-ci*q,cq=ci*p+cr*q
        const dr=((r-x)*one-(u*p-v*q))*one-(cp*p-cq*q)
        const di=((s-y)*one-(v*p+u*q))*one-(cp*q+cq*p)
        assert.ok(sq(dr,di)<=(e*one*one)**2n,'orbit outside bound')
        assert.ok(sq((dx-u)*one-2n*cp,(dy-v)*one-2n*cq)<=(f*one)**2n,'tangent outside bound')
        const key=power*64+j
        if(!reference.has(key))reference.set(key,escape(a+p,b+q,budget))
        const expected=reference.get(key)
        if(direct[j]===0xffffffff)baseline++
        else assert.equal(direct[j],expected)
        if(packet[j]===0xffffffff){
            retry++
            if(direct[j]!==0xffffffff)extra++
        }
        else assert.equal(packet[j],expected)
        checked++
    }
    console.log(order,power,orbitBits,slopeBits,n,ms.toFixed(2),baseline,retry,extra)
    return {n,retry}
}
const base=verify(0,26,10)
const strict=verify(0,40,10)
const slope=verify(0,26,16)
const deep=verify(8,26,10)
assert.ok(strict.n<base.n && slope.n<base.n && deep.n>base.n)
assert.ok(strict.retry<64)
const curved=verify(0,40,10,2)
assert.ok(curved.n>strict.n)
verify(0,52,10,2)
verify(8,40,10,2)
verify(8,52,10,2)
packet.length=0
const outside=[1,64,zoomBits,...component(3n*one),...component(0n),26,10]
assert.equal(api.distance_plan(...outside,1),0)
assert.equal(packet.length,0)
assert.equal(api.distance_batch(...outside,1),0)
assert.deepEqual(packet,Array(64).fill(1))
assert.throws(()=>api.distance_plan(...outside.slice(0,-1),97,1))
console.log({checked})

// Include the actual cost of recomputing every unresolved result.
function run(power,bits,skip){
    const view=[side,budget,zoomBits-power*2**23,...center]
    packet.length=0
    const start=performance.now()
    api.distance_batch(...view,bits,10,skip)
    const resolved=packet.map((count,j)=>{
        if(count!==0xffffffff)return count
        const i=Math.floor(j%8*(side-1)/7)+side*Math.floor(Math.floor(j/8)*(side-1)/7)
        const word=api.explorer_retry(...view,i)>>>0
        assert.notEqual(word,0xffffffff)
        return word>>>16
    })
    const elapsed=performance.now()-start
    for(const [j,count] of resolved.entries())assert.equal(count,reference.get(power*64+j))
    return elapsed
}
for(const power of [0,8]){
    const timings=[[],[],[],[],[]]
    for(let k=0;k<5;k++)for(let j=0;j<5;j++){
        const index=(j+k)%5
        timings[index].push(run(power,[26,26,40,40,52][index],[0,1,1,2,2][index]))
    }
    const median=values=>{
        values.sort((a,b)=>a-b)
        return Math.round(values[2]*10)/10
    }
    const [direct,loose,tight,second40,second52]=timings.map(median)
    console.log({power,direct,loose,tight,second40,second52})
}
