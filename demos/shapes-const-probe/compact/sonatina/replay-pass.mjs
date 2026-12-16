// Build a self-contained WebGPU test from the exact certified graph export.
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {join} from 'node:path'
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'

const [dir,emit,graph,key]=process.argv.slice(2)
const local=name=>readFileSync(new URL(name,import.meta.url),'utf8')
const proof=local('../verification/OrbitPaths.lean')
const receipt=local('../verification/orbit-trace.json')
const wasm=readFileSync(graph)
for(const [label,input] of [['Wasm',wasm],['Trace',receipt]]) {
    const hash=createHash('sha256').update(input).digest('hex')
    assert.ok(proof.includes('-- '+label+' SHA-256 '+hash))
}
const {setup,traces}=JSON.parse(receipt)
const {command,schedule,steps}=setup[key]
const pair=readFileSync(join(dir,'sona_butterfly.wasm'))
const trap=()=>{throw Error('Fe fault')}
const {instance:{exports:fe}}=await WebAssembly.instantiate(wasm,{env:{
    __fe_revert:trap,receive_input:trap,sys_wasm_log_u64:trap,
}})
const plan=[]
let start=0
for(const [i,width] of steps.entries()) {
    const publication=traces[key][i][7]
    assert.ok([0,1,2,4].includes(publication))
    const cuts=publication===4?[0,width-1]:[width-1]
    if(publication===4) assert.ok(start===0&&width>1)
    if(publication===1) assert.ok(start===0&&width===1)
    for(let d=start;d<start+width;d++) {
        const field=f=>fe.graph_word(command,schedule,d,0,f)>>>0
        assert.deepEqual([field(6),field(7),field(8),field(18)],[i,start,width,publication])
    }
    for(let j=0;j<3;j++) {
        const row=traces[key][i+j*steps.length]
        assert.deepEqual([row[0],row[1],row[7]],[start,width,publication])
    }
    const shaders={}
    for(const mode of ['trace','scheduled']) {
        const mask=mode==='trace'?(1<<width)-1:cuts.reduce((m,j)=>m|(1<<j),0)
        const file=join(dir,'pass-'+start+'-'+width+'-'+mask+'-'+mode+'.wgsl')
        execFileSync(emit,[join(dir,'sona_butterfly.wasm.sona'),file,'nt_weighted','16',String(start),String(width),String(mask)])
        shaders[mode]=readFileSync(file,'utf8')
    }
    plan.push({start,width,cuts,...shaders})
    start+=width
}
assert.equal(start,16)
const fixture={key,command,schedule,plan,graph:wasm.toString('base64'),pair:pair.toString('base64')}
console.log(`async()=>{
${local('../gpu-host.js')}
${local('../check.js').split('async function check(')[0]}
${local('check-pass.js')}
return checkPass(${JSON.stringify(fixture)})
}`)
