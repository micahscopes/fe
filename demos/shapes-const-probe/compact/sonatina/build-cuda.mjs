import {checkedPorts,layerProgram} from './pair-program.mjs'
// Compile the same manifests and Fe helper as replay-pass.mjs. One cubin
// per interval, publication mask and optional certified identity pattern.
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {join} from 'node:path'
import {execFileSync} from 'node:child_process'
import assert from 'node:assert/strict'

const [out,emit,root,flag]=process.argv.slice(2)
assert.ok(!flag||flag==='--units')
const receipt=readFileSync(new URL('../verification/orbit-trace.json',import.meta.url))
const {setup}=JSON.parse(receipt)
const trap=()=>{throw Error('unexpected host call')}
async function graph(){
    const wasm=readFileSync(join(out,'shapes_const_compact.wasm'))
    const proof=readFileSync(new URL('../verification/OrbitPaths.lean',import.meta.url),'utf8')
    for(const [label,input] of [['Wasm',wasm],['Trace',receipt]]) {
        const hash=createHash('sha256').update(input).digest('hex')
        assert.ok(proof.includes('-- '+label+' SHA-256 '+hash))
    }
    const {instance}=await WebAssembly.instantiate(wasm,{env:{
        __fe_revert:trap,receive_input:trap,sys_wasm_log_u64:trap,
    }})
    return instance.exports
}
const fe=flag?await graph():null

const run=(exe,...args)=>execFileSync(exe,args,{stdio:'inherit'})
const built=new Set()
for(const key of Object.keys(setup)){
    const ports=fe?checkedPorts(fe,setup,key,readFileSync(join(root,key,'params'))):0
    if(fe) console.log(key,'identity ports',ports.toString(16))
    const lines=readFileSync(join(root,key,'plan'),'utf8').trim().split('\n')
    const {steps}=setup[key]
    assert.equal(lines.length,steps.length*2)
    let start=0
    for(const [i,width] of steps.entries()){
        for(const [j,mode] of ['trace','scheduled'].entries()){
            const mask=mode==='trace'?(1<<width)-1:(1<<(width-1))|(key==='prefix@exposed'&&i===0?1:0)
            const [kind,a,w,m]=lines[i*2+j].split(' ')
            assert.deepEqual([kind,+a,+w,+m],[mode,start,width,mask])
            const {bits,entry}=layerProgram(ports,start,width)
            const name=join(out,'cuda-'+start+'-'+width+'-'+mask+(bits?'-u'+bits:''))
            if(built.has(name))continue
            built.add(name)
            run(emit,join(out,'sona_butterfly.wasm.sona'),name+'.ll',entry,'16',String(start),String(width),String(mask))
            run('llvm-as',name+'.ll','-o',name+'.bc')
            run('opt','-passes=default<O3>','-verify-each',name+'.bc','-o',name+'.opt.bc')
            run('llc','-mcpu=sm_90',name+'.opt.bc','-o',name+'.ptx')
            const ptx=readFileSync(name+'.ptx','utf8')
            const lanes=Math.min(256,1<<(width-1))
            assert.ok(ptx.includes('.reqntid '+lanes+', 1, 1'))
            assert.equal(ptx.match(/bar\.sync\b/g)?.length??0,width-1)
            console.log(name)
            run('ptxas','-v','-arch=sm_120',name+'.ptx','-o',name+'.cubin')
        }
        start+=width
    }
    assert.equal(start,16)
}
console.log(built.size,'distinct CUDA kernels')
