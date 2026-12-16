// Compare complete forward transforms with a late layer-one reader.
// Time the same resident queue, snapshot copy and verification path.
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {join} from 'node:path'
const [dir,order='forward',mode]=process.argv.slice(2)
if(!['forward','reverse'].includes(order))throw Error('Expected forward or reverse')
const read=name=>readFileSync(join(dir,name+'.wgsl'),'utf8')
const programs={control:read('active_visible'),tile:read('active_visible_round')}
for(const cut of [6,8,10]){
    programs['prefix'+cut]=read('snapshot_'+cut)
    programs['rest'+cut]=read('axis_'+cut+'_'+cut)
}
const hashes=Object.fromEntries(Object.entries(programs).map(
    ([name,code])=>[name,createHash('sha256').update(code).digest('hex')]))
if(mode==='hashes'){console.log(JSON.stringify(hashes));process.exit(0)}
console.log(`async()=>{
${readFileSync(new URL('check.js',import.meta.url),'utf8')}
const sources=${JSON.stringify(programs)}
const names=['cached4@joint@exposed']
const radix4={}
for(const cut of [6,8,10]){
    const id='prefix'+cut
    radix4[id]={cut,snapshot:true,first:sources[id],second:sources['rest'+cut]}
    names.push('radix4@1@'+id+'@exposed')
}
const order='${order}'
if(order==='reverse')names.reverse()
const result=await check(Object.fromEntries(names.map(name=>[name,sources.control])),65536,36,false,true,null,
    {snapshots:true,radix4,byName:{'cached4@joint@exposed':sources.tile}})
return {...result,order,hashes:${JSON.stringify(hashes)}}
}`)
