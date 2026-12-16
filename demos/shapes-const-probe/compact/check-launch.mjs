// Independent differential test. No GPU or browser required.
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
import vm from 'node:vm'
const reference=vm.runInNewContext(readFileSync(new URL('check.js',import.meta.url),'utf8')+'\nreference')
const [file,receipt]=process.argv.slice(2)
const {setup:profiles,traces}=JSON.parse(readFileSync(receipt))
let log=[], received, accept=true
const {instance:{exports:fe}}=await WebAssembly.instantiate(readFileSync(file),{env:{
    receive_input(vector,address,count){
        assert.equal(received,undefined)
        assert.equal(count,65536)
        assert.equal(address&3,0)
        received={vector,input:new Uint32Array(fe.memory.buffer,address>>>0,count).slice()}
        return +accept
    },
    sys_wasm_log_u64:x=>log.push(Number(x)), __fe_revert(){throw Error('Fe trap')}
}})
const tiles=fe.web_tiles()
assert.ok([1,2,4].includes(tiles))
for(const [entry,key] of Object.entries({saved_snapshot:'prefix@exposed',axis_private:'axes@measured',register_private:'grid@measured',group_private:'groups@measured',group_visible:'groups@exposed',cached_private:'cached@measured',cached_visible:'cached@exposed',
        local_private:'b65536@measured',local_visible:'b65536@exposed',rtx_replay:'rtx@replay'})) {
    const {command,schedule,steps}=profiles[key]
    assert.equal(fe.setup_opcode(command)>>>0,(command===4||command===5)||command===3||key.startsWith('groups@')?0xfffffff6:command)
    const call=(word,next,status=0,guard=0xdeadbeef)=>{
        log=[]
        return fe[entry](word,next,status,guard)>>>0
    }
    assert.equal(call(0,-1),steps.length)
    assert.deepEqual(log,[command,65536,512])
    assert.equal(traces[key].length,3*steps.length)
    let start=0
    for(const [i,width] of steps.entries()){
        assert.equal(call(schedule,i),steps.length)
        assert.deepEqual(log,[start,width,(command===4||command===5)?i+1:+(width>=7),(command===4||command===5)||width===8?64:width===7?512/(entry==='rtx_replay'?1:tiles):1024/(2**width),i%2,1-i%2,
            (command===4||command===5)||width>=7?0:2**width,i===steps.length-1?2:i===0&&key.endsWith('@exposed')?command===5?4:1:0])
        // Check every layer, including the interior of a fused dispatch.
        // The independently captured trace records the actual GPU calls.
        for(let d=start;d<start+width;d++){
            const field=n=>fe.graph_word(command,schedule,d,32767,n)>>>0
            assert.equal(field(6),i)
            const described=[7,8,13,14,15,16,17,18].map(field)
            assert.deepEqual(described,log)
            for(let vector=0;vector<3;vector++)
                assert.deepEqual(described,traces[key][vector*steps.length+i])
            assert.equal(field(19),0xffffffff)
            assert.equal(fe.graph_word(command,schedule^1,d,0,18)>>>0,0xffffffff)
        }
        for(const bad of [[schedule^1,i],[schedule,i,50],[schedule,i,0,0],[schedule,steps.length]]){
            assert.equal(call(...bad),0xffffffff)
            assert.deepEqual(log,[])
        }
        start+=width
    }
    assert.equal(start,16)
    console.log(entry,steps)
}
// Compare the Fe-rendered ports with the exported graph and traverse
// both outgoing edges. The exhaustive check below validates the graph
// itself against independently reconstructed shapes and dispatch traces.
let frames=0
for(const [key,{command,schedule}] of Object.entries(profiles)){
    const follow=(cursor,event)=>{
        log=[]
        return fe.graph_event(command,schedule,cursor,event,0)>>>0
    }
    for(let d=0;d<16;d++) for(const i of [0,137,32767]){
        const cursor=d*32768+i
        const field=n=>fe.graph_word(command,schedule,d,i,n)>>>0
        assert.equal(follow(cursor,21),cursor)
        assert.equal(log[0],i)
        const start=log.indexOf(0,1)+1
        assert.ok(start>1)
        const html=Buffer.from(log.slice(start)).toString()
        const ports=[...html.matchAll(/class='port'><small>(\w+)<\/small><strong>(\d+)<\/strong><span>(?:&times; &omega;<sup>(\d+)<\/sup>)?/g)]
        assert.deepEqual(ports.map(p=>p[1]),['Input','Input','Sum','Difference'])
        assert.deepEqual(ports.map(p=>Number(p[2])),[0,1,2,3].map(field))
        assert.deepEqual(ports.slice(0,2).map(p=>Number(p[3])),[4,5].map(field))
        if(key==='prefix@exposed' && d===0)
            assert.ok(html.includes(`Snapshot slots <strong>${field(2)}</strong> and <strong>${field(3)}</strong>`))
        for(const side of [0,1]){
            const slot=field(2+side)
            const next=follow(cursor,18+side)
            if(d===15) assert.equal(next,0xffffffff)
            else {
                assert.equal(next,(d+1)*32768+slot%32768)
                assert.equal(follow(next,16+Math.floor(slot/32768)),cursor)
            }
        }
        frames++
    }
}
assert.equal(frames,480)
console.log(frames,'rendered butterflies verified')
for(let vector=0;vector<3;vector++){
    log=[]
    received=undefined
    const n=fe.browser_input(vector)
    assert.equal(n,65536)
    assert.equal(log.length,0)
    assert.equal(received.vector,vector)
    const {input}=received
    let power=1
    for(let j=0;j<n;j++){
        const expected=vector===0?+(j===1):vector===1?1+ +(j===n-1):power
        assert.equal(input[j],expected)
        power=power*2%2013265921
    }
    const snapshot=new Uint32Array(n)
    for(let i=0;i<n/2;i++){
        const a=input[i],b=input[i+n/2],p=2013265921
        snapshot[2*i]=(a+b)%p
        snapshot[2*i+1]=(a+p-b)%p
    }
    for(const [kind,expected] of [[1,snapshot],[4,snapshot],[2,reference(input)]]){
        const mark=fe.arena_mark(),ptr=fe.alloc(4*n)>>>0
        new Uint8Array(fe.memory.buffer,ptr,4*n).set(new Uint8Array(expected.buffer))
        assert.equal(fe.browser_verify(vector,kind,ptr,4*n),n)
        new Uint8Array(fe.memory.buffer,ptr,4*n)[4*n-4]^=1
        assert.equal(fe.browser_verify(vector,kind,ptr,4*n),n-1)
        assert.equal(fe.browser_verify(vector,kind,ptr,4*n-4)>>>0,0xffffffff)
        fe.arena_release(mark)
    }
    console.log('vector',vector,'verified')
}

received=undefined
for(const v of [-1,3]){
    assert.equal(fe.browser_input(v)>>>0,0xffffffff)
    assert.equal(received,undefined)
}
// Alternate accepted and refused calls without a host arena rewind.
// A dropped vector must release its allocation on either return path.
const high=fe.arena_mark()
for(let i=0;i<32;i++){
    received=undefined
    accept=i%2===0
    assert.equal(fe.browser_input(i%3)>>>0,accept?65536:0xffffffff)
    assert.equal(received.vector,i%3)
    assert.equal(fe.arena_mark(),high)
}
assert.equal(log.length,0)
console.log('input lifetime verified')

if(process.argv.includes('--exhaustive')){
    const checkGraph=vm.runInNewContext(readFileSync(new URL('check-graph.js',import.meta.url),'utf8')+'\ncheckGraph')
    const summary=await checkGraph(readFileSync(file),{setup:profiles,traces},true)
    assert.equal(summary.paths,10)
    assert.equal(summary.nodes,10*16*32768)
    assert.equal(summary.fields,19)
    console.log(summary)
}
