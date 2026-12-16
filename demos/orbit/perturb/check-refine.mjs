import assert from 'node:assert/strict'
import {load} from './home-oracle.mjs'
const {api,packet}=await load(process.argv[2],'orbit_camera')
let bands=0,previews=0
for(let side=1;side<=2048;side++)for(const retained of [0,64,192,2048]){
    const seen=new Uint8Array(side)
    const levels=[64,192].filter(level=>retained<level&&level<side)
    let done=0
    for(let pass=0;pass<140;pass++){
        packet.length=0
        api.orbit_explorer_pass(side,pass,retained)
        if(!packet.length)break
        assert.equal(packet.length,4)
        const [size,y,n,completed]=packet
        if(!completed){
            const level=levels.shift()
            assert.deepEqual([size,y,n],[level,0,level])
            previews++
            continue
        }
        assert.equal(levels.length,0)
        assert.equal(size,side)
        assert.ok(n>0&&y+n<=side&&side*n<=32768)
        for(let i=y;i<y+n;i++)assert.equal(seen[i]++,0)
        done+=n
        assert.equal(completed,done)
        bands++
    }
    assert.equal(done,side)
    assert.ok(seen.every(x=>x===1))
}
console.log({sizes:2048,retained:4,bands,previews})
