import assert from 'node:assert/strict'
import {join} from 'node:path'
import {readFileSync,writeFileSync,openSync,closeSync,writeSync} from 'node:fs'
import {layerProgram} from '../pair-program.mjs'
import {compilePair} from '../compile-pair.mjs'

const [out,emit]=process.argv.slice(2)
const trap=()=>{throw Error('unexpected host call')}
const {instance:{exports:fe}}=await WebAssembly.instantiate(readFileSync(join(out,'sona_large.wasm')),
    {env:{__fe_revert:trap,receive_input:trap,sys_wasm_log_u64:trap}})
const depth=22,n=1<<depth,p=2013265921n,root=31n**((p-1n)/BigInt(n))%p
assert.equal(BigInt(fe.root()),root)
const row=new Uint32Array(n),powers=new Uint32Array(n)
let w=(1n<<32n)%p
for(let i=0;i<n;i++){powers[i]=Number(w);w=w*root%p}
assert.equal(Number(w),powers[0])
assert.equal(powers[n/2],Number(p)-powers[0])
const ports=[]
const fd=openSync(join(out,'params'),'w')
for(let d=0;d<depth;d++){
    let mask=3
    for(let i=0;i<n;i++){
        const e=fe.exponent(d,i)>>>0
        if(e>=n)throw Error('invalid phase')
        row[i]=powers[e]
        if(e)mask&=~(1<<(i>>21))
    }
    assert.equal(fe.identity(d),mask)
    ports.push(mask)
    assert.equal(writeSync(fd,row),row.byteLength)
}
closeSync(fd)
console.log('root',String(root),'ports',ports.join(''))
// A 1D grid needs width >= 7. A 128 MiB parameter binding needs width
// <= 8. Enumerate every possible placement of the longer region.
const manifest=[]
for(let wide=0;wide<3;wide++){
    let start=0
    for(let pass=0;pass<3;pass++){
        const width=pass===wide?8:7
        const local=ports.slice(start,start+width).reduceRight((bits,v)=>bits*4+v,0)
        const {entry}=layerProgram(local,0,width)
        const name='large-'+start+'-'+width
        if(!manifest.some(row=>row.endsWith(name)))
            compilePair(emit,out,join(out,name),entry,depth,start,width,1<<(width-1))
        manifest.push([start,width,local,name].join(' '))
        start+=width
    }
    assert.equal(start,depth)
}
writeFileSync(join(out,'plan'),manifest.join('\n')+'\n')
