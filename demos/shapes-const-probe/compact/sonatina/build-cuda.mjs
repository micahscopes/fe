// Compile the same manifests and Fe helper as replay-pass.mjs. One cubin
// per distinct interval and publication mask, independent of the field data.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {execFileSync} from 'node:child_process'
import assert from 'node:assert/strict'

const [out,emit,root]=process.argv.slice(2)
const {setup}=JSON.parse(readFileSync(new URL('../verification/orbit-trace.json',import.meta.url)))
const run=(exe,...args)=>execFileSync(exe,args,{stdio:'inherit'})
const built=new Set()
for(const key of Object.keys(setup)){
    const lines=readFileSync(join(root,key,'plan'),'utf8').trim().split('\n')
    const {steps}=setup[key]
    assert.equal(lines.length,steps.length*2)
    let start=0
    for(const [i,width] of steps.entries()){
        for(const [j,mode] of ['trace','scheduled'].entries()){
            const mask=mode==='trace'?(1<<width)-1:(1<<(width-1))|(key==='prefix@exposed'&&i===0?1:0)
            const [kind,a,w,m]=lines[i*2+j].split(' ')
            assert.deepEqual([kind,+a,+w,+m],[mode,start,width,mask])
            const name=join(out,'cuda-'+start+'-'+width+'-'+mask)
            if(built.has(name))continue
            built.add(name)
            run(emit,join(out,'sona_butterfly.wasm.sona'),name+'.ll','nt_weighted','16',String(start),String(width),String(mask))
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
