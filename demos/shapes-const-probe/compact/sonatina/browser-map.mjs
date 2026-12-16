// Produce a self-contained DevTools function for a single generated shader.
import {readFileSync} from 'node:fs'
const [entry,file] = process.argv.slice(2)
const target = new Map([
    ...['borrowed_pair','loop_pair','unrolled_pair'].map(k=>[k,['objects',k]]),
    ['add_first',['ordered',entry]], ['index_first',['ordered',entry]],
    ['checked_pair',['ordered',entry]], ['nt_pair',['butterfly',false]],
    ['nt_bush',['transform',true]],
]).get(entry)
if (!target || !file) throw Error('Expected ENTRY SHADER.wgsl')
const local = name => readFileSync(new URL(name,import.meta.url),'utf8')
const inline = name => local(name).replace(/^import .*$/gm,'').replace(/^export /gm,'')
const code = readFileSync(file,'utf8')
console.log(`async()=>{
${local('../gpu-host.js')}
${inline('record-map.mjs')}
${inline('check-'+target[0]+'.mjs')}
return await checkGpu(${JSON.stringify(code)},${JSON.stringify(target[1])})
}`)
