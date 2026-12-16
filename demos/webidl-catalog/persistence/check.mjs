// From the Webref scratch output directory. Only restore snapshots made here.
import assert from 'node:assert/strict'
import {readFileSync,writeFileSync,mkdtempSync,copyFileSync,statSync} from 'node:fs'
import {resolve} from 'node:path'
import {spawnSync} from 'node:child_process'
const [exe,ledger,alternate]=process.argv.slice(2)
const dir=mkdtempSync(resolve('persistence-'))
const definitions=new Map()
const idl=readFileSync('idl/webgpu.idl')
for(const row of readFileSync(ledger,'utf8').trimEnd().split('\n')){
    const [tag,file,kind,partial,name,,begin,end]=row.split('\t')
    if(tag==='definition'&&file==='idl/webgpu.idl'&&kind==='4'&&partial==='false')
        definitions.set(name,idl.subarray(+begin,+end).toString())
}
const field=name=>{
    assert(definitions.has(name),name)
    return definitions.get(name)+'\n'
}
const base=field('GPUObjectDescriptorBase')
const descriptor=field('GPUBufferDescriptor')
const stage=field('GPUProgrammableStage')
const write=(file,text)=>writeFileSync(resolve(dir,file),text)
copyFileSync('catalog',resolve(dir,'catalog'))
write('descriptor.idl',base+descriptor)
write('stage.idl',stage)
const D='GPUBufferDescriptor', S='GPUProgrammableStage'
function run(mode,expected){
    const start=performance.now()
    const result=spawnSync(resolve(exe),[mode],{cwd:dir,encoding:'utf8'})
    const ms=performance.now()-start
    if(result.error)throw result.error
    assert.equal(result.status,0,result.stderr)
    assert.equal(result.stderr,expected.map(key=>'computed '+key+'\n').join(''))
    console.log(mode,expected,statSync(resolve(dir,'snapshot.json')).size,ms.toFixed(2)+' ms')
    return result.stdout
}
const cold=run('cold',[D,S])
assert.match(cold,/\tlabel\tfalse/)
assert.equal(run('restore',[]),cold)
write('descriptor.idl',base.replace('label','caption')+descriptor)
const changed=run('restore',[D])
assert.match(changed,/\tcaption\tfalse/)
assert.equal(run('restore',[]),changed)
assert.equal(run('cold',[D,S]),changed)
write('stage.idl',stage.replace('entryPoint','entryName'))
const edited=run('restore',[S])
assert.match(edited,/\tentryName\tfalse/)
assert.equal(run('cold',[D,S]),edited)
assert.equal(run('restore',[]),edited)
if(alternate){
    assert(!readFileSync('catalog').equals(readFileSync(alternate)))
    copyFileSync(alternate,resolve(dir,'catalog'))
    const rebuilt=run('restore',[D,S])
    assert.equal(run('cold',[D,S]),rebuilt)
    assert.equal(run('restore',[]),rebuilt)
}
