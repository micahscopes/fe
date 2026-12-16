import {bindReadback} from './readback.mjs'
// Generate the preview method table. The Fe linker resolves the effective receiver.
// Fe supplies operation arities, readonly getters and dictionary fields.
// Only the closed set of preview call sites may request a host operation.
import {readFileSync,writeFileSync} from 'node:fs'
import assert from 'node:assert/strict'
const [client,output,batch,expected="37"]=process.argv.slice(2)
const files=new Map(),rows=new Map()
if(batch){
    for(const line of readFileSync(batch,'utf8').trimEnd().split('\n')){
        const receiver=line.split('\t',2)[1]
        if(!rows.has(receiver))rows.set(receiver,[])
        rows.get(receiver).push(line)
    }
}
const surfaces=new Map()
function surface(receiver,kind="interface"){
    const id=kind+' '+receiver
    if(surfaces.has(id))return surfaces.get(id)
    const methods=new Map()
    const lines=batch?rows.get(receiver):readFileSync(receiver+'.tsv','utf8').trimEnd().split('\n')
    assert(lines,'missing surface '+receiver)
    for(const line of lines){
        const [tag,type,relation,owner,file,start,end,...metadata]=line.split('\t')
        assert(tag===(kind==='dictionary'?'field':'surface')&&type===receiver&&/^[1-4]$/.test(relation))
        assert.match(file,/^idl\/[\w.-]+\.idl$/)
        if(!files.has(file))files.set(file,readFileSync(file))
        const source=files.get(file).subarray(Number(start),Number(end)).toString()
        if(kind==='dictionary'){
            const [field,required]=metadata
            assert(field && /^(true|false)$/.test(required))
            assert(!methods.has(field),'duplicate dictionary field '+field)
            methods.set(field,{owner,file,start:Number(start),end:Number(end),source,
                name:field,required:required==='true'})
            continue
        }
        const [category,name,minimum,count,variadic]=metadata
        assert(metadata.length===5 && /^[012]$/.test(category))
        if(category==='0')continue
        assert.match(name,/^[A-Za-z_][A-Za-z_0-9-]*$/)
        if(category==='2'){
            const key='get_'+name
            assert(!methods.has(key),'ambiguous getter '+receiver+'.'+name)
            methods.set(key,[{owner,file,start:Number(start),end:Number(end),source,getter:name}])
            continue
        }
        assert(/^\d+$/.test(minimum)&&/^\d+$/.test(count)&&/^(true|false)$/.test(variadic))
        const min=Number(minimum),max=variadic==='true'?null:Number(count)
        assert(min<=Number(count))
        const family=methods.get(name)??[]
        family.push({owner,file,start:Number(start),end:Number(end),min,max,source})
        methods.set(name,family)
    }
    surfaces.set(id,methods)
    return methods
}
// Read explicit host imports without transforming the client. Receiver
// types come from the binding symbols, independent of local variable names.
const bindings=new Map()
const source=readFileSync(client,'utf8').replace('port.readback(',()=>String(bindReadback))
for(const [,symbol,receiver,name] of source.matchAll(/\bhost\.((GPU[A-Za-z0-9]*|Navigator)_((?:get_)?[a-zA-Z0-9]+))\(/g)){
    const family=surface(receiver).get(name)
    assert(family,receiver+'.'+name)
    bindings.set(symbol,{receiver,name,family})
}
// Preserve the actual receiver and argument list. Native WebIDL dispatch
// handles conversions, overload resolution, exceptions and promises.
const wrappers=[]
for(const [symbol,{receiver,name,family}] of bindings){
    if(family[0].getter){
        assert.equal(family.length,1)
        const key=JSON.stringify(family[0].getter)
        wrappers.push(symbol+':(self,...args)=>{if(args.length)throw Error("arity '+symbol+'");return Reflect.apply(Object.getOwnPropertyDescriptor('+receiver+'.prototype,'+key+').get,self,[])}')
        continue
    }
    const accepted=family.map(({min,max})=>'args.length>='+min+(max===null?'':'&&args.length<='+max)).join('||')
    wrappers.push(symbol+':(self,...args)=>{if(!('+accepted+'))throw Error("arity '+symbol+'");return Reflect.apply('+receiver+'.prototype.'+name+',self,args)}')
}
// Match a projection of a linked dictionary. Argument order is explicit
// in the symbol, independent of member order and inherited defaults.
for(const [,symbol,receiver,list] of source.matchAll(/\bhost\.((GPU[A-Za-z0-9]*)_make_([A-Za-z0-9_]+))\(/g)){
    if(bindings.has(symbol))continue
    const fields=surface(receiver,'dictionary')
    const keys=list.split('_')
    assert.equal(new Set(keys).size,keys.length)
    for(const key of keys)assert(fields.has(key),receiver+'.'+key)
    for(const {name,required} of fields.values())
        assert(!required||keys.includes(name),'missing '+receiver+'.'+name)
    bindings.set(symbol,{receiver,keys,fields:[...fields.values()]})
    const members=keys.map((key,i)=>'['+JSON.stringify(key)+']:args['+i+']')
    wrappers.push(symbol+':(...args)=>{if(args.length!=='+keys.length+')throw Error("arity '+symbol+'");return {'+members.join(',')+'}}')
}
// A call outside this projection must never silently disappear.
for(const [,symbol] of source.matchAll(/\bhost\.(\w+)\s*\(/g))
    assert(bindings.has(symbol),'unsupported preview binding '+symbol)
const prelude='const host={'+wrappers.join(',\n')+'}\n'
assert.equal(bindings.size,Number(expected))
writeFileSync(output,'// Generated by webidl-catalog/preview-host.mjs from linked Fe surfaces.\n'+prelude)
writeFileSync(output+'.json',JSON.stringify(Object.fromEntries(bindings),null,2))
