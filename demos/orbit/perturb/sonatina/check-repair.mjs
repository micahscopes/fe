// Real pending pixels from the 2048 × 1082 viewport at 1,000×.
// The input order is the refinement order, independent of raster order.
import {load,escape} from '../home-oracle.mjs'
import {replay} from './replay.mjs'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
const [dir,fixture]=process.argv.slice(2)
const {req,indices}=fixture?JSON.parse(readFileSync(fixture)):
    {"indices":[2754592,2680979,2574371,2138220,1888864],"req":[2048,832,994352038,2484978284,3840448698,3187921927,2147483648,3286935599,2006099001,494163862,0]}
const {api}=await load(dir,'sona_orbit')
const [side,budget,zoom]=req
const scale=BigInt(0x800000|(zoom&0x7fffff))<<BigInt((zoom>>>23)-54)
function coordinate(i,offset){
    const [a,b,c,d]=req.slice(offset,offset+4)
    const anchor=[d&0x7fffffff,c,b,a].reduce((x,n)=>(x<<32n)+BigInt(n),0n)
    const r=2*i+1-side
    const delta=(scale*BigInt(Math.abs(r))+BigInt(side>>1))/BigInt(side)
    return ((d>>>31?-anchor:anchor)+(r<0?-delta:delta))<<928n
}
let pending=0,checked=0
const expected=indices.map((i,k)=>{
    const sample=api.orbit_repair(i,...req)>>>0
    if(sample===0xffffffff)pending++
    else if(!fixture||k%64===0){
        const detail={}
        const count=escape(coordinate(i%side,3),coordinate(side-1-Math.floor(i/side),7),budget,detail)
        assert.equal(sample>>>16,count,'iteration '+i)
        assert.ok(Math.abs((sample&65535)-(detail.phase??0))<=2,'phase '+i)
        checked++
    }
    return [0,sample]
})
if(!fixture)assert.equal(pending,0)
console.error({pixels:indices.length,pending,checked})
assert.throws(()=>api.orbit_repair(side*side,...req),/revert/)
const shader=replay(dir,'orbit_repair',[...indices,side*side],[...expected,[1,0]],!process.env.CASES_ONLY,req)
if(shader)console.log(shader)
