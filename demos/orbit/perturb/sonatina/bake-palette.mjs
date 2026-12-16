// Evaluate the exact Fe transfer once per phase, coalesce adjacent equal
// outputs, and index those runs by the upper twelve bits. No interpolation.
import {load} from '../home-oracle.mjs'
import {writeFileSync} from 'node:fs'
import {join} from 'node:path'
import assert from 'node:assert/strict'
const dir=process.argv[2]
const {api}=await load(dir,'perturb_reference')
const display=sample=>api.explorer_display(api.explorer_lab(sample))>>>0
const inside=display(0)
const offsets=[],runs=[]
let lastLab,lastRgba
for(let phase=0;phase<1<<24;phase++){
    if(!(phase&4095))offsets.push(runs.length/2)
    const lab=api.explorer_lab(0x1000000|phase)
    if(lab!==lastLab||!(phase&4095)){
        const rgba=api.explorer_display(lab)>>>0
        if(rgba!==lastRgba||!(phase&4095))runs.push(phase,rgba)
        lastLab=lab
        lastRgba=rgba
    }
}
offsets.push(runs.length/2)
const words=Uint32Array.of(inside,...offsets,...runs)
const base=1+offsets.length
function lookup(phase){
    const page=phase>>>12
    let i=words[1+page]
    while(i+1<words[2+page]&&words[base+2*i+2]<=phase)i++
    return words[base+2*i+1]
}
let longest=0
for(let i=0;i<4096;i++)longest=Math.max(longest,offsets[i+1]-offsets[i])
assert.ok(longest<=5)
for(let i=0;i<65536;i++)assert.equal(lookup((i&8191)<<11),display(0x40000000|i))
for(let phase=0;phase<1<<24;phase++)assert.equal(lookup(phase),display(0x1000000|phase))
writeFileSync(join(dir,'orbit-palette.bin'),words)
console.log({runs:runs.length/2,bytes:words.byteLength,longest,inside})
