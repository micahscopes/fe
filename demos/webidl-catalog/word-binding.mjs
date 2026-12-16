import {bindReadback} from './readback.mjs'
// The Wasm import carries a temporary word slice. WebIDL consumes the
// resulting owned Uint32Array through the existing writeBuffer binding.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'

function bindWords(memory){
    let pendingInput
    function receive_input(vector,address,count){
        const item=pendingInput
        if(!item||item.data||item.value!==vector||count<item.min||count>item.max||
            (count-item.min)%item.stride!==0||(address&3)!==0||address===0)
            throw Error('Invalid input range.')
        const buffer=memory().buffer
        const start=address>>>0
        if(start+4*count>buffer.byteLength)throw Error('Invalid input range.')
        item.data=new Uint32Array(buffer,start,count).slice()
        return 1
    }
    function read(value,min,max,stride,invoke){
        if(pendingInput||![value,min,max,stride].every(Number.isSafeInteger)||
            value<0||value>0x7fffffff||min<1||max<min||max>0x3fffffff||stride<1)
            throw Error('Invalid input request.')
        const item=pendingInput={value,min,max,stride}
        try{
            const count=invoke()
            if(!item.data||count!==item.data.length)throw Error('Invalid input.')
            return item.data
        }finally{pendingInput=undefined}
    }
    return {imports:{receive_input},read}
}

// Bind only the selected producer. Its Fe signature fixes the arity,
// signedness and result count. Wrapping it closes the synchronous loan.
export function wordBinding(bytes,manifest,producer,completion){
    assert.equal(createHash('sha256').update(bytes).digest('hex'),manifest.module.sha256)
    const incoming=manifest.imports.filter(i=>i.name==='receive_input')
    assert.deepEqual(incoming,[{module:'env',name:'receive_input',kind:'function',
        type:{params:['i32','i32','i32'],results:['i32']}}])
    const module=new WebAssembly.Module(bytes)
    assert.deepEqual(WebAssembly.Module.imports(module).filter(i=>i.name==='receive_input'),
        [{module:'env',name:'receive_input',kind:'function'}])
    assert.match(producer,/^[a-z][a-z0-9_]*$/)
    const outgoing=manifest.exports.filter(e=>e.name===producer)
    assert.equal(outgoing.length,1)
    const [entry]=outgoing
    assert.equal(entry.kind,'function')
    assert.ok(WebAssembly.Module.exports(module).some(e=>e.name===producer&&e.kind==='function'))
    for(const p of entry.params)assert.deepEqual([p.type,p.wasm],['u32',['i32']])
    assert.deepEqual(entry.result,{type:'u32',wasm:['i32']})
    const readback=completion?replyBinding(module,manifest,completion):''
    return `${completion?bindReadback:''}
${bindWords}
function wordPort(exports){
    const port=bindWords(()=>exports().memory)
    return {imports:port.imports,${readback}${producer}(key,min,max,stride,...args){
        if(args.length!==${entry.params.length})throw Error('Invalid producer arity.')
        return port.read(key,min,max,stride,()=>exports().${producer}(...args))
    }}
}`
}

// Labels matter even when adjacent arguments have the same Wasm type.
function replyBinding(module,manifest,{resolver,fields}){
    assert.match(resolver,/^[a-z][a-z0-9_]*$/)
    for(const [,type] of fields)assert.ok(['u32','bool','u64'].includes(type))
    const params=[['state','u32'],['ticket','u32'],...fields]
    assert.deepEqual(manifest.exports.filter(e=>e.name===resolver),[{
        name:resolver,kind:'function',
        params:params.map(([name,type])=>({name,type,wasm:[type==='u64'?'i64':'i32']})),
        result:{type:'u32',wasm:['i32']}
    }])
    assert.ok(WebAssembly.Module.exports(module).some(e=>e.name===resolver&&e.kind==='function'))
    return `readback:bindReadback((state,ticket,...args)=>{
        if(args.length!==${fields.length})throw Error('Invalid reply arity.')
        return exports().${resolver}(state,ticket,...args)
    }),`
}
