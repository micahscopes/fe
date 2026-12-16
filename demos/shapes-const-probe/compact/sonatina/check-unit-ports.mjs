// Mutations must never justify a specialized kernel.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {checkedPorts,layerProgram} from './pair-program.mjs'

const [dir,root]=process.argv.slice(2)
const {setup}=JSON.parse(readFileSync(new URL('../verification/orbit-trace.json',import.meta.url)))
const trap=()=>{throw Error('unexpected host call')}
const {instance:{exports:fe}}=await WebAssembly.instantiate(
    readFileSync(join(dir,'shapes_const_compact.wasm')),
    {env:{__fe_revert:trap,receive_input:trap,sys_wasm_log_u64:trap}})
const key='grid@measured'
const params=readFileSync(join(root,key,'params'))
const mask=checkedPorts(fe,setup,key,params)
assert.deepEqual(layerProgram(mask,0,3),{bits:7,entry:'nt_units,nt_left_unit,nt_weighted'})
const stale={graph_word:fe.graph_word,graph_identity_ports:(c,s)=>s===setup[key].schedule?mask^1:0}
assert.throws(()=>checkedPorts(stale,setup,key,params),/edge 0/)
params.writeUInt32LE(0,32767*4)
assert.throws(()=>checkedPorts(fe,setup,key,params),/parameter 0/)
const {instance:{exports:pair}}=await WebAssembly.instantiate(
    readFileSync(join(dir,'sona_butterfly.wasm')),
    {env:{__fe_revert:trap,receive_input:trap,sys_wasm_log_u64:trap}})
const one=268435454, p=2013265921
const words=[0,1,p-1,p,p+1,2*p,0xffffffff]
for(const x of words) for(const y of words) for(const a of [one,one+p])
    for(const b of [...words,one,one+p]) for(const high of [0,1]){
        const ref=pair.weighted_component(x,y,a,b,high)
        assert.equal(pair.specialized_component(x,y,a,b,0,high),ref)
        if(b%p===one) assert.equal(pair.specialized_component(x,y,a,b,1,high),ref)
    }
console.log('stale mask, changed coefficient and boundary residues checked')
