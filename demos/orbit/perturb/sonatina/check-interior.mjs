import assert from 'node:assert/strict'
import {load} from '../home-oracle.mjs'
import {readFileSync} from 'node:fs'
const {api}=await load(process.argv[2],'sona_orbit')
const test=(x,y)=>api.orbit_interior((x<0?0x80000000:0)|(Math.trunc(Math.abs(x)*32768)<<15)|Math.trunc(Math.abs(y)*32768))
assert.equal(test(-1,0),1)
assert.equal(test(0,0),1)
for(const x of [-1.25,-0.75,0.25])assert.equal(test(x,0),0)
const cells=new Set()
let checks=0
// Check all four corners of each accepted cell with exact integer
// inequalities. The implementation additionally bounds its full interior.
function check(x,y){
    if(Math.abs(x)>=2||Math.abs(y)>=1||!test(x,y))return
    const ix=Math.floor(Math.abs(x)*32768),iy=Math.floor(Math.abs(y)*32768)
    const key=(x<0?0x80000000:0)|(ix<<15)|iy
    if(cells.has(key))return
    cells.add(key)
    for(const a of [ix,ix+1])for(const b of [iy,iy+1]){
        const re=BigInt(x<0?-a:a),im=BigInt(b),unit=32768n
        const u=re-8192n,q=u*u+im*im
        assert.ok((re+unit)**2n+im*im<8192n**2n||4n*q*(q+u*unit)<im*im*unit*unit)
        checks++
    }
}
for(let i=0;i<32768;i++){
    const t=Math.PI*i/32768
    const x=Math.cos(t),y=Math.sin(t)
    for(const offset of [-4,-1,0,1,4]){
        const delta=offset/32768
        check(x/2-Math.cos(2*t)/4+delta,y/2-Math.sin(2*t)/4)
        check(-1+x/4+delta,y/4)
    }
}
const {req}=JSON.parse(readFileSync(new URL('./camera-1000.json',import.meta.url)))
const center=i=>(req[i+3]>>>31?-1:1)*(req[i+2]/2**32+req[i+1]/2**64+req[i]/2**96)
const zoom=new Float32Array(Uint32Array.of(req[2]).buffer)[0]
let skipped=0
for(let j=483;j<1565;j++)for(let i=0;i<2048;i++){
    const x=center(3)+(2*i+1-2048)*zoom/2048,y=center(7)-(2*j+1-2048)*zoom/2048
    if(test(x,y)){
        skipped++
        check(x,y)
    }
}
assert.ok(skipped>200000)
console.log({cells:cells.size,checks,skipped})
