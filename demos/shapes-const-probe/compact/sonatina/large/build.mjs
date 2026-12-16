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
const ports=[], projections=[], lengths=[]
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
    lengths.push(size)
    console.log(d,keep.toString(16),size)
}
closeSync(fd)
console.log('root',String(root),'ports',ports.join(''))
writeFileSync(join(out,'layout'),projections.join(' ')+'\n')
// Read Fe's compile-time covers. Check completeness independently by
// walking forward from each cut against actual serialized row lengths.
const mode=Number(compact)
const candidates=Array.from({length:fe.count(mode)},(_,i)=>fe.candidate(mode,i))
const legal=[]
function visit(start,cuts){
    if(start===depth){legal.push(cuts);return}
    let words=0
    for(let end=start+1;end<=depth;end++){
        const tile=2**(end-start)
        words+=lengths[end-1]
        if(8*tile>16384||4*words>128*2**20)break
        if(n/tile<=65535)visit(end,cuts|(1<<(end-1)))
    }
}
visit(0,0)
assert.deepEqual([...candidates].sort(),legal.sort())
const selected=fe.selected(mode)
assert.ok(candidates.includes(selected))
const widths=cuts=>{
    const result=[]
    let start=0
    for(let i=0;i<depth;i++)if(cuts&(1<<i)){
        result.push(i+1-start)
        start=i+1
    }
    return result
}
const splits=candidates.map(widths)
assert.equal(widths(selected).length,Math.min(...splits.map(s=>s.length)))
console.log('selected',widths(selected).join('+'),'among',splits.map(s=>s.join('+')).join(','))
const chosen=[]
const manifest=[]
for(const [index,split] of splits.entries()){
    let start=0
    for(const width of split){
        const local=ports.slice(start,start+width).reduceRight((bits,v)=>bits*4+v,0)
        const {entry}=layerProgram(local,0,width)
        const name='large-'+start+'-'+width
        if(!manifest.some(row=>row.endsWith(name)))
            compilePair(emit,out,join(out,name),entry,depth,start,width,1<<(width-1),
                        compact?projections.slice(start,start+width):undefined)
        const row=[start,width,local,name].join(' ')
        manifest.push(row)
        if(candidates[index]===selected)chosen.push(row)
        start+=width
    }
    assert.equal(start,depth)
}
writeFileSync(join(out,'plan'),manifest.join('\n')+'\n')
writeFileSync(join(out,'selected-plan'),chosen.join('\n')+'\n')
