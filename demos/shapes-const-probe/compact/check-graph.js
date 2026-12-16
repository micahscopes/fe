// Diagnostic only. Validate the Fe view against a completed browser run.
// Reconstruct the two non-balanced trees from the Lean witnesses.
// Record each split by leaf count, independently of the emitted masks.
function groupIntervals(visible) {
    const spans=[[0,16]]
    const right=n=>n===1?1:[1,right(n-1)]
    const left=n=>n===1?1:[left(n-1),1]
    const a=visible?[[left(4),right(4)],[1,1]]:[ [left(5),right(4)],1]
    function visit(tree,i){
        if(tree===1)return i+1
        const k=visit(tree[0],i), j=visit(tree[1],k)
        spans[k]=[i,j]
        return j
    }
    if(visit([[[a,1],1],right(4)],0)!==16)throw Error('invalid witness')
    return spans
}
async function checkGraph(bytes, receipt, exhaustive=false) {
    if (!receipt.traces && (receipt.n!==65536 || !receipt.resident)) throw Error('unsupported graph')
    const {instance}=await WebAssembly.instantiate(bytes,{env:{receive_input(){throw Error('Unexpected input vector')},sys_wasm_log_u64(){throw Error("unexpected graph output")},__fe_revert(){throw Error('Fe graph trap')}}})
    const query=(...args)=>instance.exports.graph_word(...args)>>>0
    let nodes=0, paths=0
    for (const [name,{command,schedule,steps}] of Object.entries(receipt.setup)) {
        if (!command || !schedule || !steps) throw Error('missing schedule')
        const grouped=name.startsWith('groups@')?groupIntervals(name.endsWith('@exposed')):null
        const trace=receipt.traces?.[name]
        if(receipt.traces){
            if(!trace||trace.length!==3*steps.length)throw Error('incomplete dispatch trace')
            for(const [i,row] of trace.entries()){
                if(row.length!==8||row[1]!==steps[i%steps.length])throw Error('wrong dispatch width')
            }
        }else{
            const runs=receipt.samples.filter(row=>row.name===name)
            if(!runs.length||runs.some(row=>row.passNs.length!==steps.length))throw Error('missing execution')
        }
        if (query(command,schedule^1,0,0,0)!==0xffffffff) throw Error('accepted stale schedule')
        let start=0
        for (const [pass,width] of steps.entries()) {
            const stride=65536/2**width
            for (let d=start;d<start+width;d++) {
                let lo=0, hi=16
                if(name==='grid@measured'||name==='axes@measured'||name==='prefix@exposed'){
                    // Fold quartets on each axis from the left.
                    if(d%2){lo=d-1;hi=d+1}
                    else if(d!==start){lo=start;hi=d+2}
                } else if(grouped) [lo,hi]=grouped[d]
                else if (d!==0) {
                    while (d!==(lo+hi)/2) {
                        const mid=(lo+hi)/2
                        if (d<mid) hi=mid
                        else lo=mid
                    }
                }
                const before=2**lo, after=2**(16-hi), prefix=2**d
                const phase=i=>Math.floor(i%prefix/before)*Math.floor(i/prefix/after)*before*after
                const bit=2**start, span=2**(d-start)
                for(let i=0;i<32768;i+=exhaustive?1:251) {
                    const sum=2*prefix*Math.floor(i/prefix)+i%prefix
                    const region=Math.floor(i/prefix)*bit%stride+i%bit
                    const local=Math.floor(i/(span*stride))*span+Math.floor(i/bit)%span
                    const want=[i,i+32768,sum,sum+prefix,phase(i),phase(i+32768),
                        pass,start,width,region,local,before,after]
                    if(trace)want.push(...trace[pass].slice(2))
                    for(let field=0;field<want.length;field++) {
                        const got=query(command,schedule,d,i,field)
                        if(got!==want[field]) throw Error([name,d,i,field,got,want[field]].join(' '))
                    }
                    nodes++
                }
            }
            start+=width
        }
        if(start!==16) throw Error('incomplete schedule')
        paths++
    }
    if(!paths) throw Error('no graph')
    return {paths,nodes,fields:receipt.traces?19:13}
}
