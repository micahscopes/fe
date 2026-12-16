// Emit an external DevTools test. No benchmark artifacts are deployed.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {createHash} from 'node:crypto'
const [dir,order='forward']=process.argv.slice(2)
if(!['forward','reverse'].includes(order))throw Error('Expected forward or reverse')
const local=file=>readFileSync(new URL(file,import.meta.url),'utf8')
const load=file=>readFileSync(join(dir,file+'.wgsl'),'utf8')
const assets={radix4:local('radix4.wgsl'),kernel:load('active_private'),
              tile:load('active_private_round'),bush:load('b65536'),cached:load('cached4')}
// Insert the exact generated functions into the external control.
// Fail closed when the emitted module changes shape.
function section(src,begin,end) {
    const a=src.indexOf(begin), b=src.indexOf(end,a)
    if(a<0||b<=a||a!==src.lastIndexOf(begin))throw Error('Missing unique '+begin)
    return src.slice(a,b)
}
const emitted=assets.tile
const functions=section(emitted,'struct Mont31_', 'fn active_private_round(')
    +section(emitted,'fn scaled_word(', 'fn exchange_pair(')
const [field]=functions.match(/Mont31_\w+/)
if(/\bfault\b/.test(functions))throw Error('Field now has effects')
const original=section(assets.radix4,'fn high(', 'fn butterfly(')
for(const [label,expr] of Object.entries({
    canonical:'mul('+field+'(x),'+field+'(y)).f0',
    scaled:'scaled_word(x,y).f0',
})){
    assets[label]=assets.radix4.replace(original,functions+
        'fn weight(x:u32,k:u32)->u32 { let y=params[1u+k]; return '+expr+'; }\n')
}
const grid=process.argv.includes('grid')
if(grid)assets.grid=load('register_round')
if(process.argv.includes('sweep'))for(const t of [1,2,4])assets['tiles'+t]=load('register_'+t)
if(process.argv.includes('axes'))for(const cut of [6,8,10]){
    assets['axis'+cut]={cut,first:load('axis_'+cut+'_0'),second:load('axis_'+cut+'_'+cut)}
}
const hashes=Object.fromEntries(Object.entries(assets).map(
    ([name,code])=>[name,createHash('sha256').update(typeof code==='string'?code:JSON.stringify(code)).digest('hex')]))
if(process.argv[4]==='hashes'){console.log(JSON.stringify(hashes));process.exit(0)}
console.log(`async()=>{
${local('check.js')}
const {radix4,canonical,scaled,kernel,tile,bush,cached,grid,...sweep}=${JSON.stringify(assets)}
const programs=[['cached4@joint@active',kernel],['radix4@1@manual',kernel],['cached4@measured@bush',bush],
                ['radix4@1@canonical',kernel],['radix4@1@scaled',kernel]]
if(grid)programs.push(['radix4@1@grid',kernel])
for(const name of Object.keys(sweep))programs.push(['radix4@1@'+name,kernel])
const order='${order}'
if(order==='reverse')programs.reverse()
const result=await check(Object.fromEntries(programs),65536,36,false,true,null,
    {radix4:{manual:radix4,canonical,scaled,grid,...sweep},byName:{'cached4@joint@active':tile,'cached4@measured@bush':cached}})
return {...result,order,hashes:${JSON.stringify(hashes)}}
}`)
