// Generate only closed data and proof applications. The candidate lower
// bounds computed here are untrusted. Lean checks every offered edge.
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'

const [file,receipt]=process.argv.slice(2)
const bytes=readFileSync(file), raw=readFileSync(receipt)
const source=readFileSync(new URL('src/lib.fe',import.meta.url),'utf8')
const hash=data=>createHash('sha256').update(data).digest('hex')
const rows=name=>JSON.parse(source.split('const '+name+':')[1].split('=')[1].split('\n]')[0].replace(/,\s*$/,'')+']')
const regular=rows('INTERVALS'), layouts=rows('TILE_COSTS')
assert.equal(regular.length,16)
const gapNs=Number(source.match(/const BROWSER_GAP: u32 = ([0-9]+)/)[1])
assert.deepEqual(layouts.map(row=>row.length),[10,10,10])
const {setup,traces}=JSON.parse(raw)
let log=[]
const {instance:{exports:fe}}=await WebAssembly.instantiate(bytes,{env:{receive_input(){throw Error('Unexpected input vector')},
    sys_wasm_log_u64:x=>log.push(Number(x)),__fe_revert(){throw Error('trap')}
}})
assert.equal(fe.explorer_page(),10)
const controls=String.fromCharCode(...log)
assert.equal((controls.match(/<option /g)??[]).length,10)
// Cover every listener, graph button and key, plus unknown handles
// and both sides of the input bound. Check the emitted operation order.
for(const handler of [0,1,2,3,4,5,6,0xffffffff])
for(const button of [...Array(30).keys(),0xffffffff])
for(const key of [0,1,2,3,4,5])
for(const index of [0,32767,32768,0xffffffff]){
    const action=fe.explorer_route(handler,button,key,index)>>>0
    const expected=action&1024?[1]:[]
    if(handler===5&&button<3){
        assert.equal(action,2048)
        const plan=setup[button===0?'prefix@exposed':'groups@exposed']
        expected.push(4,plan.command,plan.schedule)
    }else assert.equal(action&2048,0)
    if((action&255)!==255)expected.push(2,action&255)
    if(action&256)expected.push(3,0,1)
    if(action&512)expected.push(3,1,0)
    log=[]
    fe.explorer_respond(handler,button,key,index)
    assert.deepEqual(log,expected)
}
for(const unknown of [0,0xfffffff5,0xfffffffa,0xfffffffc,0xffffffff])
    assert.equal(fe.shader_pair(unknown)>>>0,0xffffffff)
for(const [id,x] of [[2,1],[0,0],[1,513],[0xffffffff,512]]){
    log=[]
    assert.equal(fe.encode_pass(id,x),1)
    assert.deepEqual(log,[])
}
// Exhaust all sixteen-pipeline reply orders and every invalid single reply
// at each pending set. This check exercises the emitted Wasm directly.
log=[]
const initial=fe.pipeline_batch()
assert.equal(initial,131071)
const slots=Array.from({length:16},(_,i)=>i)
assert.deepEqual(log,slots.flatMap(x=>[x,x,x]))
const counted=new Map()
function completions(state,slots){
    assert.equal(state,65536+slots.reduce((mask,x)=>mask|(1<<x),0))
    if(counted.has(state))return counted.get(state)
    for(const x of [...Array(17).keys(),0xffffffff]){
        assert.equal(fe.pipeline_reply(state,x,x,0),0)
        assert.equal(fe.pipeline_reply(state,x,x^1,1),0)
        if(!slots.includes(x))assert.equal(fe.pipeline_reply(state,x,x,1),0)
    }
    if(!slots.length)return 1
    const count=slots.reduce((n,x)=>n+completions(fe.pipeline_reply(state,x,x,1),
        slots.filter(y=>y!==x)),0)
    counted.set(state,count)
    return count
}
assert.equal(completions(initial,slots),20922789888000)
assert.equal(fe.pipeline_reply(0,0,0,1),0)
function checkEncoder(id,x){
    log=[]
    assert.equal(fe.encode_pass(id,x),0)
    assert.deepEqual(log,[1,id,2,0,0,2,1,1,3,x,4])
}
checkEncoder(0,512)
function layout(entry,args,expected){
    log=[]
    assert.equal(fe[entry](...args),expected.length?0:1)
    assert.deepEqual(log,expected)
}
const bytesPerVector=65536*4
function queue(name,args,state,commands){
    log=[]
    assert.equal(fe[name](...args)>>>0,state)
    assert.deepEqual(log,commands)
}
const guard=0xdeadbeef
for(const size of [8,12,bytesPerVector+8,bytesPerVector+12]){
    queue('queue_issue',[2,size],3,[1,0,2,1,0,size])
    queue('queue_issue',[3,size],0,[])
}
for(const size of [0,4,9,16,bytesPerVector,0xffffffff])queue('queue_issue',[2,size],0,[])
for(const state of [0,1,0xfffffffe,0xffffffff])queue('queue_issue',[state,8],0,[])
queue('queue_resolve',[3,3,0,guard,1],4,[3])
queue('queue_resolve',[3,3,50,guard,1],0,[3])
queue('queue_resolve',[3,3,0,guard,0],0,[3])
queue('queue_resolve',[3,3,0,0,1],0,[3])
queue('queue_resolve',[5,3,0,guard,1],0,[])
queue('queue_resolve',[4,3,0,guard,1],0,[])
queue('queue_resolve',[0xfffffffd,0xfffffffd,0,guard,1],0xfffffffe,[3])
for(let n=0;n<=6;n++)queue("release_buffers",[n],0,Array.from({length:n},(_,i)=>n-i-1))
for(const n of [7,0xffffffff])queue("release_buffers",[n],1,[])
layout('allocate_buffers',[65536],[0,4,140,1,4,136,2,bytesPerVector+8,140,
    3,bytesPerVector+4,140,4,bytesPerVector+4,140,5,bytesPerVector+8,9])
for(const n of [0,65535,65537,0xffffffff])layout('allocate_buffers',[n],[])
for(let n=0;n<=7;n++)queue('release_saved',[n],0,Array.from({length:n},(_,i)=>n-i-1))
queue('release_saved',[8],1,[])
layout('allocate_saved',[65536],[0,4,140,1,4,136,2,bytesPerVector+8,140,
    3,bytesPerVector+4,140,4,bytesPerVector+4,140,5,bytesPerVector+12,9,6,bytesPerVector+4,140])
for(const n of [0,65535,65537,0xffffffff])layout('allocate_saved',[n],[])
// Check the complete descriptor stream, including groups unused by a profile.
log=[]
fe.bind_groups()
assert.deepEqual(log,[
    0,0,0,3,3,4,2, 1,0,0,3,4,3,2, 4,0,1,1,0,
    2,1,0,3,3,4,2, 3,1,0,3,4,3,2, 5,1,1,1,0,
    6,0,0,3,3,2,1,
])
const sharedBindings=log.slice()
log=[]
fe.axis_groups()
assert.deepEqual(log,[...sharedBindings,7,2,0,3,4,3,2,8,2,1,1,0])
const axes=log.slice()
log=[]
fe.saved_groups()
assert.deepEqual(log,[...axes.slice(0,19),2,1,0,4,3,4,2,6,...axes.slice(33)])
const statusCopy=[0,0,5,0,4]
const record=(id,x,copy)=>[5,6,0,7,1,id,2,0,0,2,1,1,3,x,4,...copy,8]
layout('record_commands',[0,512,2,0],record(0,512,[...statusCopy,2,0,5,4,4,2,bytesPerVector+4,5,8,4]))
const savedCopy=[...statusCopy,4,bytesPerVector,5,4,4,6,0,5,8,bytesPerVector,6,bytesPerVector,5,bytesPerVector+8,4]
layout('readback_copies',[1,4],savedCopy)
layout('readback_copies',[0,4],[])
layout('record_commands',[1,64,1,4],record(1,64,savedCopy))
for(const args of [[0,64,1,4],[1,63,1,4],[1,64,0,4],[2,64,1,4],[1,1,2,0],[0,1,2,1],[0,1,3,0],[1,1,0,3],[0,0,0,0],[1,513,1,1],[2,1,0,0]])
    layout('record_commands',args,[])
layout('readback_copies',[2,0],[...statusCopy,2,0,5,4,4,2,bytesPerVector+4,5,8,4])
for(const dst of [0,1])for(const publication of [0,1,2]){
    const slot=3+dst
    const message=[...statusCopy,slot,bytesPerVector,5,4,4]
    if(publication)message.push(slot,0,5,8,bytesPerVector)
    layout('readback_copies',[dst,publication],message)
    for(const id of [0,1])for(const x of [1,512])
        layout('record_commands',[id,x,dst,publication],record(id,x,message))
}
for(const pair of [[2,1],[2,2],[3,0],[0,3],[0xffffffff,0],[0,0xffffffff]])
    layout('readback_copies',pair,[])
const call=(entry,word,pass)=>{
    log=[]
    const count=fe[entry](word,pass,0,0xdeadbeef)>>>0
    assert(count>0&&count<=16)
    return [count,log]
}
const lean=JSON.stringify
console.log("import Readers\nimport Association")
console.log('-- Wasm',hash(bytes),'receipt',hash(raw),'Fe source',hash(source))
console.log('open Readers Readers.Certificate\nset_option maxHeartbeats 4000000')
function outgoing(tag){
    const marker='const PRICE_'+tag+': NativePlan = priced_outgoing<16>('
    const [rows,gaps]=JSON.parse('['+source.split(marker)[1].split(')')[0].replace(/,\s*]/g,']')+']')
    assert.equal(rows.length,16)
    assert.equal(gaps.length,4)
    return rows.map((row,i)=>row.map((x,k)=>x && i+[1,2,4,7][k]<16?x+gaps[k]:x))
}
function lowerBounds(costs,gap,visible){
    const v=Array(17).fill(0)
    for(let i=15;i>=0;i--){
        const options=[1,2,4,7].map((w,j)=>{
            const price=costs[i][j]
            if(!price||i+w>16||(visible&&i===0&&w!==1))return Infinity
            return price+(i+w===16?0:gap)+v[i+w]
        })
        v[i]=Math.min(...options)
        assert(Number.isSafeInteger(v[i]))
    }
    return v
}
const arena=4*65536*4+32
function waves(budget,width){
    log=[]
    assert.equal(fe.profile_waves(budget),width)
    assert.equal(log.length,width?20:0)
    return Array.from({length:log.length/2},(_,i)=>log.slice(i*2,i*2+2))
}
const savedArena=arena+bytesPerVector+8
waves(savedArena-1,0)
const serial=waves(savedArena,1), paired=waves(savedArena+arena,2)
assert.deepEqual(waves(savedArena+arena-1,1),serial)
assert.deepEqual(waves(3*1024*1024,2),paired)
const bases=new Map(serial)
assert.equal(bases.size,10)
assert.deepEqual([...paired].sort(),[...serial].sort())
const waits=new Map(Object.values(setup).map(({command,steps})=>[command,1+3*steps.length]))
function span(list){
    let sum=0
    for(let i=0;i<list.length;i+=2)sum+=Math.max(...list.slice(i,i+2).map(([c])=>waits.get(c)))
    return sum
}
function optimum(list){
    if(!list.length)return 0
    if(list.length===1)return waits.get(list[0][0])
    return Math.min(...list.flatMap((a,i)=>list.slice(i+1).map(b=>
        span([a,b])+optimum(list.filter(x=>x!==a&&x!==b)))))
}
assert.equal(span(paired),optimum(serial))
for(const [c,b] of paired)for(const [d,e] of paired)if(c!==d){
    assert(b+2*waits.get(c)<e||e+2*waits.get(d)<b)
    queue('queue_resolve',[b+1,e+1,0,guard,1],0,[])
    log=[]
    assert.equal(fe.profile_step(c,0,e,e,0,guard)>>>0,0xffffffff)
    assert.deepEqual(log,[])
}
for(const [entry,name] of Object.entries({cached_private:'cached@measured',cached_visible:'cached@exposed',
        local_private:'b65536@measured',local_visible:'b65536@exposed',rtx_replay:'rtx@replay',
        saved_snapshot:'prefix@exposed',axis_private:'axes@measured',register_private:'grid@measured',group_private:'groups@measured',group_visible:'groups@exposed'})){
    assert(controls.includes(`<option data-entry='${entry}' value='${name}'>`))
    const {command,schedule,steps}=setup[name]
    const grouped=name.startsWith('groups@')
    assert.equal(fe.shader_pair(command),command===5?6:command===4?5:command===3?4:grouped?(entry==='group_visible'?3:2):entry==='rtx_replay'?1:0)
    const pair=fe.shader_pair(command)
    queue('pipeline_range',[command],pair>=5?3:2,[pair===6?13:2*pair,+(pair===6)])
    for(const [cursor,event,value,word] of [
        [0,16,0,schedule],[15*32768,19,0,schedule],[0,20,32768,schedule],
        [16*32768,21,0,schedule],[0,23,0,schedule],[0,22,0,schedule^1]
    ]){
        log=[]
        assert.equal(fe.graph_event(command,word,cursor,event,value)>>>0,0xffffffff)
        assert.deepEqual(log,[])
    }
    const [count,init]=call(entry,0,-1)
    assert.deepEqual(init,[command,65536,512])
    assert.equal(count,steps.length)
    const trace=steps.map((w,i)=>{
        const [n,row]=call(entry,schedule,i)
        assert.equal(n,count)
        assert.equal(row[1],w)
        checkEncoder(row[2],row[3])
        return row
    })
    assert.deepEqual(traces[name],[...trace,...trace,...trace],entry+" differs from WebGPU calls")
    // Query the display independently of the queue trace. These fields
    // must not depend on which butterfly is selected within a layer.
    const fields=[6,7,8,13,14,15,16,17,18]
    const views=Array.from({length:16},(_,depth)=>{
        const read=(i,f)=>fe.graph_word(command,schedule,depth,i,f)>>>0
        const row=fields.map(f=>read(0,f))
        for(let i=1;i<32768;i++)for(let j=0;j<fields.length;j++){
            if(read(i,fields[j])!==row[j])throw Error(entry+' inconsistent layer '+depth+' at '+i)
        }
        return row
    })
    // Read all 15 interior nodes from the markup that the visitor sees.
    // Layer zero has no join. Compare displayed intervals to the graph
    // descriptors and send the selected and alternative gaps to Lean.
    const decisions=[]
    for(let d=0;d<16;d++){
        log=[]
        assert.equal(fe.draw_graph(command,schedule,d,137),0)
        const html=String.fromCharCode(...log)
        const bars=[...html.matchAll(/data-event='(\d+)' style='grid-area:(\d+)\/(\d+)\/auto\/(\d+)' aria-label='Layer (\d+), factors (\d+) to (\d+)' aria-pressed='(true|false)'>L(\d+)<\/button>/g)]
        assert.equal(bars.length,15)
        const spans=bars.map(m=>[+m[3]-1,+m[4]-1])
        for(const [index,m] of bars.entries()){
            const k=index+1, [lo,hi]=spans[index]
            const row=1+spans.filter(([a,b],i)=>i!==index&&a<=lo&&hi<=b).length
            assert.deepEqual([+m[1],+m[2],+m[5],+m[6],+m[7],m[8],+m[9]],
                             [k,row,k+1,lo+1,hi,String(d===k),k+1])
            assert(lo<k&&k<hi)
            assert.equal(fe.graph_word(command,schedule,k,137,11),2**lo)
            assert.equal(fe.graph_word(command,schedule,k,137,12),2**(16-hi))
        }
        const estimate=html.match(/<p class='estimate'>([^<]+)<\/p>/)?.[1]
        assert.equal(!!estimate,grouped&&d!==0)
        if(!d)continue
        const [lo,hi]=spans[d-1]
        const phase=i=>Math.floor((i%2**d)/2**lo)*Math.floor(i/2**(d+16-hi))*2**(lo+16-hi)
        assert(html.includes('Layer '+(d+1)+' joins '+2**(d-lo)+' &times; '+2**(hi-d)+
            ' points. At butterfly 137 the two root exponents are '+phase(137)+' and '+phase(32905)+'.'))
        if(!grouped)continue
        if(hi===lo+2){
            assert.equal(estimate,'Two factors have only one possible split.')
            decisions.push([lo,d,hi,0,0,0])
        }else{
            const tie=estimate.match(/splitting after factor (\d+) ties with splitting after factor (\d+)\./)
            const win=estimate.match(/splitting after factor (\d+) saves an estimated (\d+) ns over the next best split after factor (\d+)\./)
            assert(tie||win)
            assert.equal(Number((tie||win)[1]),d)
            decisions.push([lo,d,hi,Number(tie?tie[2]:win[3]),tie?0:Number(win[2]),+!!tie])
        }
    }
    if(entry==='cached_private'){
        const cover=trace.flatMap(([start,width,,groups])=>[start,width,groups])
        for(const stale of [0,schedule^1]){
            log=[]
            assert.equal(fe.square_launches(stale),0)
            assert.deepEqual(log,[])
        }
        log=[]
        assert.equal(fe.square_launches(schedule),2*count+1)
        assert.deepEqual(log,[...cover,0,0,65536/64,...cover])
    }
    // Walk the serial driver independently, using the recorded launches
    // and the per-entry CTFE cover as separate oracles.
    const base=bases.get(command), end=base+2*(1+traces[name].length)
    function drive(ready,word,action,expected,fault=0,sentinel=guard,origin=base){
        log=[]
        assert.equal(fe.profile_step(command,word,origin,ready,fault,sentinel)>>>0,action)
        assert.deepEqual(log,expected)
    }
    const reject=0xffffffff
    drive(base,0,1,[command,512,1,0,4,grouped||command===5||command===4||command===3?0xfffffff6:command,2,0,4,guard])
    drive(base,schedule,reject,[])
    drive(base-2,0,reject,[])
    drive(0xfffffffc,0,reject,[],0,guard,0xfffffffc)
    for(const [index,row] of traces[name].entries()){
        const ready=base+2*(index+1)
        const vector=Math.floor(index/count), first=index%count===0
        const writes=first?[3+row[4],0,bytesPerVector,vector,
            3,bytesPerVector,4,guard,4,bytesPerVector,4,guard]:[]
        if(row[7]===4)writes.push(6,bytesPerVector,4,guard)
        writes.push(2,0,4,row[0])
        if(row[6])writes.push(2,bytesPerVector+4,4,row[6])
        drive(ready,schedule,2,[vector,+first,...row,...writes])
        drive(ready,schedule^1,reject,[])
        drive(ready,schedule,reject,[],50)
        drive(ready,schedule,reject,[],0,0)
        drive(ready-1,schedule,reject,[])
    }
    drive(end,schedule,0,[])
    drive(end,schedule,reject,[],50)
    drive(end+2,schedule,reject,[])
    const saved=entry==='saved_snapshot'
    if(saved||entry==='axis_private'||entry==='register_private'){
        if(saved||entry==='axis_private'){
            const cut=schedule>>>28
            assert([6,8,10].includes(cut))
            assert.deepEqual(trace,[[0,cut,1,64,0,1,0,saved?4:0],[cut,16-cut,2,64,1,0,0,2]])
            const observations=JSON.parse(readFileSync(new URL(saved?'prefix-profile.json':'axis-profile.json',import.meta.url))).rows
            const medians=observations.map(({cut,ns})=>{
                assert.equal(ns.length,36)
                const samples=ns.slice().sort((a,b)=>a-b)
                return [cut,Math.round((samples[17]+samples[18])/2)]
            })
            assert.deepEqual(medians.map(row=>row[0]),saved?[6,8,10,0]:[6,8,10])
            console.log(`namespace ${entry}
def offers : List (List Nat) := ${lean(medians)}
def chosen : Nat := ${cut}
-- Each side has at least two whole quartets and at most ten bits.
theorem complete (k : Nat) (lo : 4 ≤ k) (hi : k ≤ 10)
    (other : 16 - k ≤ 10) (even : k % 2 = 0) :
    k ∈ offers.map (fun row => row.headD 0) := by
  change k ∈ ${lean(medians.map(row=>row[0]))}
  simp
  omega
theorem cheapest : offers.any (fun row => row.headD 0 == chosen &&
    offers.all (fun alt => (row[1]?).getD 0 ≤ (alt[1]?).getD 0)) = true := by decide +kernel
#print axioms cheapest
end ${entry}`)
        }else{
            assert.deepEqual(trace,[[0,8,1,64,0,1,0,0],[8,8,1,64,1,0,0,2]])
        }
        console.log(`namespace ${entry}
def launches : List (List Nat) := ${lean(trace)}
def displayed : List (List Nat) := ${lean(views)}
theorem projection : displayed = layerViews 0 launches := by decide +kernel
theorem coverage : displayed.length = 16 := by decide +kernel
#print axioms projection
end ${entry}`)
        continue
    }
    const visible=name.endsWith('@exposed'), cached=name.startsWith('cached@')
    const tiles=layouts[Math.log2(fe.web_tiles())]
    assert(tiles)
    const replay=entry==="rtx_replay"
    const costs=replay?outgoing("B"):regular.map((row,i)=>[...row,cached?(tiles[i]??0):0])
    const gap=replay?0:gapNs
    const v=lowerBounds(costs,gap,visible)
    log=[]
    assert.equal(fe.draw_graph(command,schedule,8,137),0)
    const frame=String.fromCharCode(...log)
    const highlighted=[...frame.matchAll(/<tr aria-current='true'><th scope='row'>[^<]+<\/th><td>([^<]+)<\/td><td>([0-9]+)<\/td>/g)]
    assert.equal(highlighted.length,1)
    assert.equal(highlighted[0][1],steps.join(' + '))
    if(grouped){
        // These shapes use the same launch geometry as the corresponding
        // bush runs. Their trees and prices have independent certificates.
        const baseline=visible?'cached_visible':'cached_private'
        assert.deepEqual(trace,traces[visible?'cached@exposed':'cached@measured'].slice(0,count))
        console.log(`namespace ${entry}
def launches : List (List Nat) := ${lean(trace)}
def displayed : List (List Nat) := ${lean(views)}
def alternatives : List (List Nat) := ${lean(decisions)}
theorem splits : Association.Joint.Active.decisions ${lean(steps)} = alternatives := by native_decide
example : Association.Joint.Active.decisions ${lean(steps)} ≠ alternatives.reverse := by native_decide
#print axioms splits
theorem geometry : launches = ${baseline}.launches := by decide +kernel
theorem projection : displayed = layerViews 0 launches := by decide +kernel
theorem coverage : displayed.length = 16 := by decide +kernel
theorem widths : launches.map (fun row => row[1]!) = ${visible?'[1,7,1,7]':'[2,7,7]'} := by decide +kernel
theorem estimate : (Association.Joint.Active.target ${visible} + 500) / 1000 = ${Number(highlighted[0][2])} := by decide +kernel
#print axioms geometry
#print axioms projection
#print axioms estimate
end ${entry}`)
        continue
    }
    assert.equal(Number(highlighted[0][2]),v[0])
    if(replay){
        assert(source.includes('static_assert(WINNER.tree == 0)'))
        for(const tag of ['L','R']){
            const alt=outgoing(tag), bound=lowerBounds(alt,0,false)
            console.log(`def prices${tag} : Profile := ⟨${lean(alt)}, 0, false, 1⟩
def dual${tag} : List Nat := ${lean(bound)}
theorem against${tag} (c : Nat) (h : Path (edge prices${tag}) 0 16 c) : ${v[0]} ≤ c := by
  have lo : lower prices${tag} dual${tag} = true := by decide +kernel
  exact Nat.le_trans (show ${v[0]} ≤ value dual${tag} 0 by decide +kernel) (alternative lo rfl h)
#print axioms against${tag}`)
        }
    }
    const bad=trace.map(row=>row.slice())
    bad[0][7]=visible?0:1
    const wrong=v.slice()
    wrong[0]++
    console.log(`namespace ${entry}
def prices : Profile := ⟨${lean(costs)}, ${gap}, ${visible}, ${cached?fe.web_tiles():1}⟩
def dual : List Nat := ${lean(v)}
def launches : List (List Nat) := ${lean(trace)}
theorem checked : valid prices dual 0 0 launches = true := by decide +kernel
def displayed : List (List Nat) := ${lean(views)}
theorem projection : displayed = layerViews 0 launches := by decide +kernel
theorem coverage : displayed.length = 16 := by
  rw [projection]
  simpa using layerCoverage checked
example : displayed ≠ layerViews 0 ${lean(bad)} := by decide +kernel
#print axioms projection
#print axioms coverage
theorem best : Path (edge prices) 0 16 ${v[0]} ∧
    ∀ alt, Path (edge prices) 0 16 alt → ${v[0]} ≤ alt :=
  verified prices dual launches (by decide +kernel) rfl checked
example : valid prices dual 0 0 ${lean(bad)} = false := by decide +kernel
example : lower prices ${lean(wrong)} = false := by decide +kernel
#print axioms checked
#print axioms best
end ${entry}`)
}

// Each alternative must use one common physical layout. Give Lean
// lower bounds for both independently chosen paths at that layout.
const chosen=layouts[Math.log2(fe.web_tiles())]
const costsFor=row=>regular.map((p,i)=>[...p,row[i]??0])
const [a,b]=[false,true].map(vis=>lowerBounds(costsFor(chosen),gapNs,vis)[0])
for(const [i,row] of layouts.entries()){
    const costs=costsFor(row)
    const [u,v]=[false,true].map(vis=>lowerBounds(costs,gapNs,vis))
    console.log(`namespace layout${2**i}
def hidden : Profile := ⟨${lean(costs)}, ${gapNs}, false, ${2**i}⟩
def visible : Profile := ⟨${lean(costs)}, ${gapNs}, true, ${2**i}⟩
def h : List Nat := ${lean(u)}
def v : List Nat := ${lean(v)}
theorem joint (x y : Nat) (px : Path (edge hidden) 0 16 x)
    (py : Path (edge visible) 0 16 y) :
    Path (edge cached_private.prices) 0 16 ${a} ∧
    Path (edge cached_visible.prices) 0 16 ${b} ∧ ${a} + ${b} ≤ x + y := by
  have hx : lower hidden h = true := by decide +kernel
  have hy : lower visible v = true := by decide +kernel
  exact ⟨cached_private.best.1, cached_visible.best.1,
    Nat.le_trans (show ${a} + ${b} ≤ value h 0 + value v 0 by decide +kernel)
      (Nat.add_le_add (alternative hx rfl px) (alternative hy rfl py))⟩
#print axioms joint
end layout${2**i}`)
}

// A path may choose a different pipeline at every edge. One potential
// must satisfy the Bellman inequalities for all three physical layouts.
const flexible=layouts[0].map((_,i)=>Math.min(...layouts.map(row=>row[i]).filter(Boolean)))
for(const visible of [false,true]){
    const key=visible?'visible':'hidden', entry=visible?'cached_visible':'cached_private'
    const v=lowerBounds(costsFor(flexible),gapNs,visible)
    const target=visible?b:a
    assert.equal(v[0],target)
    console.log(`namespace mixed_${key}
def dual : List Nat := ${lean(v)}
def allowed (i j c : Nat) :=
  edge layout1.${key} i j c ∨ edge layout2.${key} i j c ∨ edge layout4.${key} i j c

theorem boundAll : ∀ i j c, allowed i j c → value dual i ≤ c + value dual j := by
  have h1 : lower layout1.${key} dual = true := by decide +kernel
  have h2 : lower layout2.${key} dual = true := by decide +kernel
  have h4 : lower layout4.${key} dual = true := by decide +kernel
  intro i j c h
  rcases h with h|h|h
  · exact bound h1 i j c h
  · exact bound h2 i j c h
  · exact bound h4 i j c h

theorem lowerAll {i j c : Nat} (terminal : value dual j = 0)
    (path : Path allowed i j c) : value dual i ≤ c := by
  induction path with
  | done i => exact Nat.le_of_eq terminal
  | step h _ ih =>
    exact Nat.le_trans (boundAll _ _ _ h) (Nat.add_le_add_left (ih terminal) _)

theorem best (c : Nat) (path : Path allowed 0 16 c) :
    Path (edge ${entry}.prices) 0 16 ${target} ∧ ${target} ≤ c :=
  ⟨${entry}.best.1, lowerAll rfl path⟩
#print axioms best
end mixed_${key}`)
}

// Compare both publication routes on the first actual dispatch. Layer
// correctness is checked separately by the three full-vector controls.
console.log(`namespace first_layer
def retained : List Nat := ${lean(traces['prefix@exposed'][0])}
def boundary : List Nat := ${lean(traces['groups@exposed'][0])}
theorem routes : firstServes retained 65536 (.snapshot) = true ∧
    firstServes retained 65535 (.snapshot) = false ∧
    firstServes retained 65536 (.beforeNext) = false ∧
    firstServes boundary 0 (.beforeNext) = true ∧
    firstServes boundary 0 (.snapshot) = true := by decide +kernel
#print axioms routes
end first_layer`)

// An isolated job must consume precisely the pipelines and bindings
// used in the independently captured full batch, with the same epoch.
log=[]
assert.equal(fe.profile_waves(3*1024*1024),2)
const epochs=new Map()
for(let i=0;i<log.length;i+=2)epochs.set(log[i],log[i+1])
for(const [name,{command,schedule}] of Object.entries(setup)){
    const saved=name==='prefix@exposed'
    const bytes=4*4*65536+32+(saved?4*65536+8:0)
    log=[]
    assert.equal(fe.selected_batch(command,bytes-1),0)
    assert.deepEqual(log,[])
    const start=({prefix:13,axes:10,grid:8,rtx:2})[name.split('@')[0]]??
        (name.startsWith('groups@')?(name.endsWith('exposed')?6:4):0)
    const slots=new Set([start]), groups=new Set([4,6])
    for(const [,,pipe,,src] of traces[name]){
        slots.add(start+pipe)
        groups.add(pipe===2?7:2*pipe+src)
        groups.add(pipe===2?8:4+pipe)
    }
    let state=fe.selected_batch(command,bytes)
    const ordered=[...slots].sort((x,y)=>x-y)
    assert.deepEqual(log,[epochs.get(command),schedule,bytes,...ordered.flatMap(x=>[x,x,x])])
    assert.equal(state,65536+ordered.reduce((m,x)=>m|(1<<x),0))
    for(let i=0;i<16;i++)if(!slots.has(i))assert.equal(fe.pipeline_reply(state,i,i,1),0)
    for(const slot of ordered.reverse())state=fe.pipeline_reply(state,slot,slot,1)
    assert.equal(state,65536)
    log=[]
    assert.equal(fe.selected_groups(command),[...groups].reduce((m,x)=>m|(1<<x),0))
    const seen=[]
    for(let pc=0;pc<log.length;pc+=4+log[pc+3])seen.push(log[pc])
    assert.deepEqual(seen.sort(),[...groups].sort())
}
for(const unknown of [0,0xfffffffa,0xffffffff]){
    log=[]
    assert.equal(fe.selected_batch(unknown,0xffffffff),0)
    assert.equal(fe.selected_groups(unknown),0)
    assert.deepEqual(log,[])
}
