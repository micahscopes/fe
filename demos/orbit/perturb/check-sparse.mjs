// Independently replay the original uncertain samples and the 844-wide regression. The CPU
// retry and the device both address the absolute, uncut lattice.
import assert from 'node:assert/strict'
import {home,load,component,round,escape} from './home-oracle.mjs'
const dir=process.argv[2]
const {api}=await load(dir,'perturb_reference')
const {budget,re,im,zoom,zoomBits}=await home(dir)
const center=[...component(round(re)),...component(round(im))]
let checked=0
for(const [side,indices] of [
    [844,[31920]],
    [128,[610,4675,5937,6993]],
    [256,[1633,2015,6548,9618,11255,14789,16279,18378,18907,23127,24572,31883,
        34456,34670,35173,35513,41106,41212,41724,44024,49887,50309,51438,56025,59600,60134]],
]){
    for(const i of indices){
        const dx=BigInt(2*(i%side)+1-side)*zoom/BigInt(side)
        const dy=BigInt(side-1-2*Math.floor(i/side))*zoom/BigInt(side)
        const detail={}
        const expected=escape(re+dx,im+dy,budget)
        assert.notEqual(expected,null)
        assert.equal(escape(round(re)+round(dx),round(im)+round(dy),budget,detail),expected)
        const sample=api.explorer_retry(side,budget,zoomBits,...center,i)>>>0
        assert.equal(sample>>>16,expected,'pixel '+i)
        assert.ok(Math.abs((sample&65535)-(detail.phase??0))<=2,'phase '+i)
        checked++
    }
    for(const i of [side*side,0xffffffff])
        assert.throws(()=>api.explorer_retry(side,budget,zoomBits,...center,i))
}
console.log({checked,refused:6})
