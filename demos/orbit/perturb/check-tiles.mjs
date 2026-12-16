import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
const tilePhase=new Function(readFileSync(new URL('tiles.js',import.meta.url),'utf8')+'\nreturn tilePhase')()
const trace=[]
const {instance:{exports:camera}}=await WebAssembly.instantiate(readFileSync(process.argv[2]),{
    env:{sys_wasm_log_u64:n=>trace.push(Number(n)),__fe_revert(){throw Error('camera trap')}}
})
for(const [side,width,height] of [[2048,2048,1082],[2048,1083,2048],[2047,2047,2047],[2048,2048,2048],[1501,1451,1500],[1415,1415,1415]]){
    const seen=new Uint8Array(side*side)
    for(let i=0;i<80;i++){
        trace.length=0
        camera.orbit_explorer_pass(side,i,0,width,height)
        if(!trace.length)break
        const [,first,,,stride,left]=trace
        if(!left)continue
        const {slots,origins,lanes}=tilePhase(side,width,height,first,stride)
        assert.ok(origins.length&&origins.length*16<=131072)
        for(const [k,slot] of slots.entries()){
            const lane=lanes[k]
            assert.equal(slot,origins[lane>>4]+((lane>>2)&3)*side+(lane&3))
            assert.equal(seen[slot]++,0)
        }
    }
    const x=Math.floor((side-width)/2),y=Math.floor((side-height)/2)
    for(let j=y;j<y+height;j++)assert.ok(seen.subarray(j*side+x,j*side+x+width).every(v=>v===1))
    assert.equal(seen.reduce((a,v)=>a+v,0),width*height)
}
console.log('Tile coverage and lane order verified on six camera grids')
