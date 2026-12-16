import assert from 'node:assert/strict'
import {home,load,component,round,escape} from './home-oracle.mjs'
const {budget,re,im,zoom}=await home(process.argv[2])
const {api:reference}=await load(process.argv[2],'perturb_reference')
assert.equal(budget,1856)
const expected=[0,1487,0,0,1286,994,0,1677,1126]
let unresolved=0,certain=0,changed=0,deepMatches=0
for(const y of [-1,0,1])for(const x of [-1,0,1]){
    const a=re+BigInt(x)*zoom/2n,b=im+BigInt(y)*zoom/2n
    const original=escape(a,b,budget),represented=escape(round(a),round(b),budget)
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
