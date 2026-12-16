// Package-time diagnostic. The Fe linker resolves the effective receiver.
// WebIDL2 decodes member spans until the Fe member parser covers this syntax.
// Only the closed set of preview call sites may request a host operation.
import {readFileSync,writeFileSync} from 'node:fs'
import {createRequire} from 'node:module'
import assert from 'node:assert/strict'
import {resolve} from 'node:path'
const [page,output,parser]=process.argv.slice(2)
const {parse}=createRequire(import.meta.url)(resolve(parser))
const surfaces=new Map()
function surface(receiver){
    if(surfaces.has(receiver))return surfaces.get(receiver)
    const methods=new Map()
    for(const line of readFileSync(receiver+'.tsv','utf8').trimEnd().split('\n')){
        const [tag,type,relation,owner,file,start,end]=line.split('\t')
        assert(tag==='surface'&&type===receiver&&/^[1-4]$/.test(relation))
        assert.match(file,/^idl\/[\w.-]+\.idl$/)
        const source=readFileSync(file).subarray(Number(start),Number(end)).toString()
        const [iface]=parse('interface '+receiver+' { '+source+' };')
        assert.equal(iface.members.length,1)
        const member=iface.members[0]
        if(member.type!=='operation'||member.special||!member.name)continue
        const args=member.arguments
        const min=args.filter(x=>!x.optional&&!x.variadic).length
        const max=args.some(x=>x.variadic)?null:args.length
        const family=methods.get(member.name)??[]
        family.push({owner,file,start:Number(start),end:Number(end),min,max,source})
        methods.set(member.name,family)
    }
    surfaces.set(receiver,methods)
    return methods
}
const sites=[
    ['navigator.gpu','GPU'],['adapter','GPUAdapter'],['device.queue','GPUQueue'],
    ['device','GPUDevice'],['pipeline','GPUComputePipeline'],['encoder','GPUCommandEncoder'],
    ['pass','GPUComputePassEncoder'],['read','GPUBuffer'],['arena[slot]','GPUBuffer']
]
const bindings=new Map()
const original=readFileSync(page,'utf8')
const start=original.indexOf('async function runProfiles(')
const end=original.indexOf('\nconst assets=',start)
assert(start>0&&end>start)
let body=original.slice(start,end)
for(const [expr,receiver] of sites){
    const methods=surface(receiver)
    const escaped=expr.replace(/[.\[\]]/g,'\\$&')
    const call=new RegExp('(?<![\\w$.])'+escaped+'\\.(\\w+)\\((\\)?)','g')
    let count=0
    body=body.replace(call,(_,name,closed)=>{
        const family=methods.get(name)
        assert(family,receiver+'.'+name)
        const symbol=receiver+'_'+name
        bindings.set(symbol,{receiver,name,family})
        count++
        return 'host.'+symbol+'('+expr+(closed?')':',')
    })
    assert(count,expr)
}
// Preserve the actual receiver and argument list. Native WebIDL dispatch
// handles conversions, overload resolution, exceptions and promises.
const wrappers=[]
for(const [symbol,{receiver,name,family}] of bindings){
    const accepted=family.map(({min,max})=>'args.length>='+min+(max===null?'':'&&args.length<='+max)).join('||')
    wrappers.push(symbol+':(self,...args)=>{if(!('+accepted+'))throw Error("arity '+symbol+'");return Reflect.apply('+receiver+'.prototype.'+name+',self,args)}')
}
const prelude='const host={'+wrappers.join(',\n')+'}\n'
assert.equal(bindings.size,25)
writeFileSync(output,original.slice(0,start)+prelude+body+original.slice(end))
writeFileSync(output+'.json',JSON.stringify(Object.fromEntries(bindings),null,2))
