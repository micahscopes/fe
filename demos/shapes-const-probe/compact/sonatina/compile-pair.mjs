import {execFileSync} from 'node:child_process'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import assert from 'node:assert/strict'

const run=(exe,...args)=>execFileSync(exe,args,{stdio:'inherit'})
export function compilePair(emit,out,name,entry,depth,start,width,mask,projections,placement=[],local=0){
    run(emit,join(out,'sona_butterfly.wasm.sona'),name+'.ll',entry,String(depth),String(start),String(width),String(mask),
        ...(projections?[projections.join(',')]:[]),...placement.map(String),...(local?[String(local)]:[]))
    run('llvm-as',name+'.ll','-o',name+'.bc')
    run('opt','-passes=default<O3>','-verify-each',name+'.bc','-o',name+'.opt.bc')
    run('llc','-mcpu=sm_90',name+'.opt.bc','-o',name+'.ptx')
    const ptx=readFileSync(name+'.ptx','utf8')
    const lanes=Math.min(256,1<<(width-1))
    assert.ok(ptx.includes('.reqntid '+lanes+', 1, 1'))
    const privateCount=local.toString(2).replaceAll("0","").length
    assert.equal(ptx.match(/bar\.sync\b/g)?.length??0,width-1-privateCount)
    console.log(name)
    run('ptxas','-v','-arch=sm_120',name+'.ptx','-o',name+'.cubin')
}
