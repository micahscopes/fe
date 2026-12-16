// Independent central differences. Neither offset orbit carries a derivative.
import {home,load,component,round,escape} from './home-oracle.mjs'
import assert from 'node:assert/strict'
const dir=process.argv[2]
const {api,packet}=await load(dir,'perturb_reference')
const {budget,re,im,zoom,zoomBits}=await home(dir)
const one=1n<<1024n, h=one>>240n
const real=x=>Number(x>>512n)*2**-512
function orbit(a,b,n){
    let x=0n,y=0n
    for(let k=0;k<n;k++)
        [x,y]=[((x*x-y*y)>>1024n)+a,((2n*x*y)>>1024n)+b]
    return [x,y]
}
let worstD=0,worstDE=0,checked=0,refused=0,bounded=0
const times=[]
function check(a,b,side,i){
    const center=[...component(a),...component(b)]
    const x=a+round(BigInt(2*(i%side)+1-side)*zoom/BigInt(side))
    const y=b+round(BigInt(side-1-2*Math.floor(i/side))*zoom/BigInt(side))
    const n=escape(x,y,budget)
    packet.length=0
    const start=performance.now()
    const got=api.distance_sample(side,budget,zoomBits,...center,i)>>>0
    times.push(performance.now()-start)
    if(got===0xffffffff){assert.equal(packet.length,0);refused++;return}
    assert.equal(got,n)
    if(!n){assert.equal(packet.length,0);bounded++;return}
    assert.equal(packet.length,4)
    const [u,v,s,m]=packet
    const [x1,y1]=orbit(x+h,y,n),[x2,y2]=orbit(x-h,y,n)
    const dx=real(x1-x2)*2**239,dy=real(y1-y2)*2**239
    const speed=Math.hypot(dx,dy)
    const r=Math.hypot(...orbit(x,y,n).map(real))
    const de=r*Math.log(r)/speed
    const errD=Math.hypot((u-2**29)*2**(s-28)-dx,(v-2**29)*2**(s-28)-dy)/speed
    const errDE=Math.abs(m*2**(-s-28)/de-1)
    assert.ok(errD < 0.001 && errDE < 0.001,JSON.stringify({side,i,n,errD,errDE}))
    worstD=Math.max(worstD,errD)
    worstDE=Math.max(worstDE,errDE)
    checked++
}
for(const [a,b] of [[0n,0n],[3n*one,0n],[one,one],[-one,one],[-one,0n],[one,-one]])
    check(a,b,1,0)
const controls={checked,refused,bounded}
times.length=0
for(let i=0;i<64;i++)check(round(re),round(im),8,i)
times.sort((a,b)=>a-b)
console.log({controls,checked,refused,bounded,worstD,worstDE,medianMs:times[32],budget})
assert.deepEqual(controls,{checked:4,refused:0,bounded:2})
assert.deepEqual({checked,refused,bounded},{checked:39,refused:0,bounded:31})
assert.equal(api.distance_sample(1,budget,zoomBits,...component(6n*one),...component(0n),0)>>>0,0xffffffff)
assert.throws(()=>api.distance_sample(1,budget,zoomBits,...component(0n),...component(0n),1))

// Compare the first-order prediction to each actual trajectory at the
// same iteration. Stop at the first escape so no escaped point is skipped.
packet.length=0
const a=round(re),b=round(im)
const reached=api.distance_prefix(budget,...component(a),...component(b))
const coordinate=([l,m,h,s])=>{
    const value=BigInt(l)+(BigInt(m)<<32n)+(BigInt(h)<<64n)+(BigInt(s&0x7fffffff)<<96n)
    return (s>=2**31?-value:value)<<928n
}
assert.ok(reached>0)
assert.equal(packet.length,11*(Math.floor(Math.log2(reached))+1))
let blocks=0
for(let n=1;n<=reached;n*=2){
    const record=packet.slice(Math.log2(n)*11)
    const x=coordinate(record),y=coordinate(record.slice(4))
    const u=(record[8]-2**29)*2**(record[10]-28)
    const v=(record[9]-2**29)*2**(record[10]-28)
    let worstOrbit=0,worstTangent=0,early=false
    for(let i=0;i<64;i++){
        const p=round(BigInt(2*(i%8)-7)*zoom/8n)
        const q=round(BigInt(7-2*Math.floor(i/8))*zoom/8n)
        if(escape(a+p,b+q,n)!==0){early=true;break}
        const [r,s]=orbit(a+p,b+q,n)
        const [r1,s1]=orbit(a+p+h,b+q,n),[r2,s2]=orbit(a+p-h,b+q,n)
        const dx=real(r1-r2)*2**239,dy=real(s1-s2)*2**239
        const tx=real(r-x),ty=real(s-y)
        worstOrbit=Math.max(worstOrbit,Math.hypot(tx-u*real(p)+v*real(q),ty-u*real(q)-v*real(p))/Math.hypot(tx,ty))
        worstTangent=Math.max(worstTangent,Math.hypot(dx-u,dy-v)/Math.hypot(dx,dy))
    }
    if(early){console.log('escape before or at',n);break}
    console.log(n,worstOrbit,worstTangent)
    assert.ok(Number.isFinite(worstOrbit+worstTangent))
    if(n===1)assert.equal(worstOrbit+worstTangent,0)
    if(n<=64)assert.ok(worstOrbit<0.001 && worstTangent<0.001)
    // At this camera the tangent is more sensitive than the orbit.
    if(n===128)assert.ok(worstOrbit<0.005 && worstTangent>0.005)
    blocks++
}
assert.ok(blocks>=8)

// Same coordinates, same budget. Alternate measurement order and keep
// BigInt checks outside the timed region. No host work overlaps the calls.
const center=[...component(a),...component(b)]
const durations=[[],[]]
for(let pass=0;pass<4;pass++)for(let i=0;i<64;i++){
    const args=[8,budget,zoomBits,...center,i]
    const counts=[]
    for(const j of [pass%2,1-pass%2]){
        packet.length=0
        const sample=j?api.distance_sample:api.explorer_retry
        const start=performance.now()
        const result=sample(...args)>>>0
        durations[j].push(performance.now()-start)
        counts[j]=j?result:result>>>16
    }
    assert.equal(counts[0],counts[1])
}
const median=xs=>xs.sort((x,y)=>x-y)[Math.floor(xs.length/2)]
const [retryMs,distanceMs]=durations.map(median)
console.log({retryMs,distanceMs,ratio:distanceMs/retryMs})
