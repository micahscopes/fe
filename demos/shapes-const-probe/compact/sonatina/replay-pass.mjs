import {checkedPorts,layerProgram} from './pair-program.mjs'
// Build a self-contained WebGPU test from the exact certified graph export.
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {join} from 'node:path'
import {readFileSync,writeFileSync,mkdirSync} from 'node:fs'
import {passFixture} from './pass-fixture.mjs'
import vm from 'node:vm'
import assert from 'node:assert/strict'

const args=process.argv.slice(2)
const bench=args.at(-1)==='--bench'
if(bench) args.pop()
const specialize=args.at(-1)==='--units'
if(specialize) args.pop()
const [dir,emit,graph,key,native]=args
assert.ok(!bench||!native)
if(native) mkdirSync(join(native,key),{recursive:true})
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
const manifest=[]
const pair=readFileSync(join(dir,'sona_butterfly.wasm'))
const trap=()=>{throw Error('Fe fault')}
const {instance:{exports:fe}}=await WebAssembly.instantiate(wasm,{env:{
    __fe_revert:trap,receive_input:trap,sys_wasm_log_u64:trap,
}})
const ports=specialize?checkedPorts(fe,setup,key):0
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
    const program=layerProgram(ports,start,width)
    const shaders={}
    for(const mode of ['trace','scheduled']) {
        const mask=mode==='trace'?(1<<width)-1:cuts.reduce((m,j)=>m|(1<<j),0)
        const name='pass-'+start+'-'+width+'-'+mask+'-'+mode
        const file=native?join(native,key,name+'.spv'):join(dir,name+'.wgsl')
        execFileSync(emit,[join(dir,'sona_butterfly.wasm.sona'),file,program.entry,'16',String(start),String(width),String(mask)])
        if(native) manifest.push([mode,start,width,mask,name+'.spv'].join(' '))
        else shaders[mode]=readFileSync(file,'utf8')
    }
    plan.push({start,width,cuts,parameters:program.entry.split(',').some(f=>f!=='nt_units'),...shaders})
    start+=width
}
assert.equal(start,16)
const fixture={key,bench,specialize,command,schedule,plan,graph:wasm.toString('base64'),pair:pair.toString('base64')}
const oracle=local('../check.js').split('async function check(')[0]
if(native) {
    const {reference,variedInputs}=vm.runInNewContext(oracle+'\n;({reference,variedInputs})')
    const {params,vectors}=await passFixture(fixture,reference,variedInputs)
    const write=(name,data)=>writeFileSync(join(native,key,name),data)
    write('params',params)
    let i=0
    for(const {input,cuts} of vectors()) {
        write('input'+i,input)
        write('cuts'+i,cuts)
        i++
    }
    assert.equal(i,3)
    write('plan',manifest.join('\n')+'\n')
} else console.log(`async()=>{
${local('pass-host.js')}
${oracle}
${local('pass-fixture.mjs').replace('export async','async')}
${local('check-pass.js')}
return checkPass(${JSON.stringify(fixture)})
}`)
