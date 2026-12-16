import assert from 'node:assert/strict'
import {load} from './home-oracle.mjs'
const {api,packet}=await load(process.argv[2],'orbit_camera')
let cohorts=0,previews=0,pixels=0
for(let side=1;side<=2048;side++)for(const retained of [0,64,192,2048]){
    const width=retained===64?Math.ceil(390*side/844):retained===192?1:side
    const height=retained===2048?Math.ceil(9*side/16):side
    const x0=(side-width)>>1,y0=(side-height)>>1
    const levels=[64,192].filter(level=>retained<level&&level<side)
    const seen=new Set(),residues=new Set()
    let done=0,last
    for(let pass=0;pass<140;pass++){
        packet.length=0
        api.orbit_explorer_pass(side,pass,retained,width,height)
        if(!packet.length)break
        assert.equal(packet.length,7)
        const [size,first,w,h,stride,left,overlap]=packet
        assert.equal(overlap,Number(pass>0&&left>1))
        if(!left){
            const level=levels.shift()
            assert.deepEqual(packet,[level,0,level,level,1,0,0])
            previews++
            continue
        }
        assert.equal(levels.length,0)
        assert.equal(size,side)
        const x=first%side-x0,y=Math.floor(first/side)-y0
        assert.ok(x>=0&&x<stride&&y>=0&&y<stride)
        assert.equal(w,Math.ceil((width-x)/stride))
        assert.equal(h,Math.ceil((height-y)/stride))
        assert.ok(w*h>0&&w*h<=65536)
        if(last)assert.equal(left,last-1)
        else assert.ok(w*h<=17408) // ceil on both axes of a 65536-point parent
        // Each grid is a union of residue classes modulo 16. Disjoint
        // classes plus the area equality prove exact coverage.
        assert.equal(16%stride,0)
        for(let a=x;a<Math.min(16,width);a+=stride)
            for(let b=y;b<Math.min(16,height);b+=stride){
                assert.ok(!residues.has(a+16*b))
                residues.add(a+16*b)
            }
        last=left
        assert.ok(!seen.has(first))
        seen.add(first)
        done+=w*h
        cohorts++
    }
    assert.equal(last,1)
    assert.equal(done,width*height)
    pixels+=done
}
console.log({sizes:2048,variants:4,cohorts,previews,pixels})
