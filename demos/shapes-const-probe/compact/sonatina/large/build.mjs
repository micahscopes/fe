import assert from 'node:assert/strict'
import {join} from 'node:path'
import {readFileSync,writeFileSync,openSync,closeSync,writeSync} from 'node:fs'
import {layerProgram} from '../pair-program.mjs'
import {compilePair} from '../compile-pair.mjs'

const [out,emit,flag]=process.argv.slice(2)
assert.ok(!flag||flag==='--compact')
const compact=flag==='--compact'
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
const ports=[], projections=[]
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
    const keep=compact?fe.projection(d)>>>0:n-1
    assert.ok(keep<n)
    projections.push(keep)
    // Check factorization through the projected address for every slot.
    for(let i=0;i<n;i++) if(row[i]!==row[i&keep]) throw Error('invalid projection at '+d+' '+i)
    // Ascending submasks give exactly the dense low-to-high bit order.
    let size=0,slot=0
    do {
        row[size++]=row[slot]
        slot=(slot-keep)&keep
    } while(slot)
    assert.equal(writeSync(fd,row.subarray(0,size)),4*size)
    console.log(d,keep.toString(16),size)
}
closeSync(fd)
console.log('root',String(root),'ports',ports.join(''))
writeFileSync(join(out,'layout'),projections.join(' ')+'\n')
// Retain the three original controls. Compact tables additionally allow
// two 11-layer regions within the same per-binding budget.
const splits=[[8,7,7],[7,8,7],[7,7,8]]
if(compact) splits.push([11,11])
const manifest=[]
for(const split of splits){
    let start=0
    for(const width of split){
        const local=ports.slice(start,start+width).reduceRight((bits,v)=>bits*4+v,0)
        const {entry}=layerProgram(local,0,width)
        const name='large-'+start+'-'+width
        if(!manifest.some(row=>row.endsWith(name)))
            compilePair(emit,out,join(out,name),entry,depth,start,width,1<<(width-1),
                        compact?projections.slice(start,start+width):undefined)
        manifest.push([start,width,local,name].join(' '))
        start+=width
    }
    assert.equal(start,depth)
}
writeFileSync(join(out,'plan'),manifest.join('\n')+'\n')
