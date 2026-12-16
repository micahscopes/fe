// Package public synthetic rows only. The CPU reference supplies the hash
// of every potential publication, including the complete endpoints.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {createHash} from 'node:crypto'
const read=name=>readFileSync(join(process.argv[2],name))
const local=name=>readFileSync(new URL(name,import.meta.url),'utf8')
const hash=data=>createHash('sha256').update(data).digest('hex')
const [tile,group,steps,rows,columns]=JSON.parse(read('lower.plan'))
assert.deepEqual([tile,group,steps,rows,columns],[64,15,15,64,36])
const bytes=rows*columns*20
const reference=read('cuts.expected')
assert.equal(reference.length,steps*bytes)
assert.deepEqual(reference.subarray(-bytes),read('lower.expected'))
const expected=Array.from({length:steps},(_,i)=>hash(reference.subarray(i*bytes,(i+1)*bytes)))
const stops=JSON.parse(read('cuts.plan'))
assert.equal(stops.length,28)
const paths=Array.from({length:14},(_,i)=>{
    const [a,b]=stops.slice(i*2,i*2+2)
    const peak=Math.max(a,b-a,15-b)
    assert.ok(0<a&&a<b&&b<15&&peak<=7&&(i+1===a||i+1===b))
    for(let x=1;x<14;x++)for(let y=x+1;y<15;y++)
        if(i+1===x||i+1===y)assert.ok(Math.max(x,y-x,15-y)>=peak)
    return [a,b,15]
})
const sources=['lower','cuts'].map(name=>read(name+'.wgsl').toString())
const hashes=sources.map(hash)
const args={sources,hashes,paths,expected,lanes:rows*columns}
console.log('async()=>{'+local('../../shapes-const-probe/compact/gpu-host.js')+'\n'+
    local('checkpoints.js')+'\nreturn measureCheckpoints('+JSON.stringify(args)+')}')
