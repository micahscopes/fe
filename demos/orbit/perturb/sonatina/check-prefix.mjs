// Independent Q1024 interval replay of each proposed prefix on small
// full grids and a sample of the dense camera. Partial prefixes count too.
import {escape,load} from '../home-oracle.mjs'
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
const {api}=await load(process.argv[2],'sona_orbit')
const {req}=JSON.parse(readFileSync(new URL('./camera-1000.json',import.meta.url)))
let pixels=0,partial=0,whole=0,refused=0
for(const [side,budget,zoom,...words] of [
    [17,32,0x40400000,...Array(8).fill(0)],
    [16,64,0x3e000000,...req.slice(3)],
    [19,32,0x3d000000,0,0,0x20000000,0x80000001,0,0,0,0x80000000],
    req
]){
    const scale=BigInt(0x800000|(zoom&0x7fffff))<<BigInt((zoom>>>23)-54)
    function coordinate(i,offset){
        const [a,b,c,d]=words.slice(offset,offset+4)
        const anchor=[d&0x7fffffff,c,b,a].reduce((x,n)=>(x<<32n)+BigInt(n),0n)
        const r=2*i+1-side
        const delta=(scale*BigInt(Math.abs(r))+BigInt(side>>1))/BigInt(side)
        return ((d>>>31?-anchor:anchor)+(r<0?-delta:delta))<<928n
    }
    const dense=side===2048
    for(const edge of [2,4,8,16,32].filter(n=>n<side)){
        const step=dense?509:edge
        for(let y=dense?483:0;y<=side-edge;y+=step)for(let x=0;x<=side-edge;x+=step){
            const centre=(y+edge/2)*side+x+edge/2
            const prefix=n=>api.orbit_tile(centre,edge,side,n,zoom,...words)
            const n=prefix(budget)
            assert.equal(prefix(budget/2),Math.min(n,budget/2))
            if(!n){refused++;continue}
            if(n===budget)whole++
            else partial++
            const stride=dense?edge-1:1
            for(let j=y;j<y+edge;j+=stride)for(let i=x;i<x+edge;i+=stride){
                assert.equal(escape(coordinate(i,0),coordinate(side-1-j,4),n),0,
                    JSON.stringify({side,edge,i,j,n}))
                pixels++
            }
        }
    }
}
assert.ok(whole && partial && refused)
console.log({whole,partial,refused,pixels})
