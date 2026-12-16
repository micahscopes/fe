import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'

// The epoch belongs to Fe. A browser handle can wrap or be reused, so
// each one-shot callback also closes over its own registration object.
function animationPort(scope,exports,current){
    const provider=frameProvider(scope)
    let pending,packet,capacity
    function sys_wasm_log_u64(word){
        if(!packet||packet.length>=capacity)throw Error('Unexpected animation command')
        packet.push(word)
    }
    function record(limit,invoke){
        if(packet)throw Error('Nested camera command')
        packet=[]
        capacity=limit
        try{
            invoke()
            return packet
        }finally{packet=undefined}
    }
    function watch(owner,registered,handle){
        return record(2,()=>exports().orbit_watch_frame(current(),owner,registered,handle))
    }
    function sync(){
        const job=pending
        if(!job)return
        const words=watch(job.owner,true,job.handle)
        if(!words.length)return
        if(words.length!==2||words[0]!==2n||words[1]!==BigInt(job.handle))
            throw Error('Invalid animation cancellation')
        pending=undefined
        try{provider.cancel(job.handle)}finally{job.done(null)}
    }
    function sequence(owner){
        let start,last
        return function next(){
            if(pending)throw Error('Animation callback already pending')
            return new Promise((done,fail)=>{
                function request(){
                    const words=watch(owner,false,0)
                    if(!words.length)return done(null)
                    if(words.length!==2||words[0]!==1n||words[1]!==BigInt.asIntN(64,owner))
                        throw Error('Invalid animation request')
                    const job={owner,done}
                    job.handle=provider.request(stamp=>{
                        if(pending!==job)return
                        pending=undefined
                        try{
                            const ms=Math.floor(stamp)
                            if(ms<0||!Number.isSafeInteger(ms))throw Error('Invalid frame clock')
                            const time=BigInt(ms)
                            const code=exports().orbit_tick(current(),owner,start!==undefined,start??0n,last??0n,time)
                            if(code===0)return done(null)
                            if(code===1)return request()
                            if(code<2||code>257)throw Error('Invalid frame reply')
                            start??=time
                            last=time
                            done({time,progress:code-2})
                        }catch(e){fail(e)}
                    })
                    pending=job
                }
                request()
            })
        }
    }
    return {imports:{sys_wasm_log_u64},sequence,sync,record}
}

export function animationBinding(bytes,manifest){
    assert.equal(createHash('sha256').update(bytes).digest('hex'),manifest.module.sha256)
    const module=new WebAssembly.Module(bytes)
    const prefix=[['active','u64'],['owner','u64']]
    for(const [name,fields,result] of [
        ['orbit_watch_frame',[['registered','bool'],['handle','u32']],null],
        ['orbit_tick',[['begun','bool'],['start','u64'],['last','u64'],['now','u64']],{type:'u32',wasm:['i32']}],
    ]){
        const params=[...prefix,...fields].map(([name,type])=>({name,type,wasm:[type==='u64'?'i64':'i32']}))
        assert.deepEqual(manifest.exports.filter(e=>e.name===name),[{name,kind:'function',params,result}])
        assert(WebAssembly.Module.exports(module).some(e=>e.name===name&&e.kind==='function'))
    }
    assert.deepEqual(manifest.imports.filter(e=>e.name==='sys_wasm_log_u64'),[
        {module:'env',name:'sys_wasm_log_u64',kind:'function',type:{params:['i64'],results:[]}}
    ])
    return readFileSync(new URL('frame-host.js',import.meta.url),'utf8')+'\n'+animationPort
}
