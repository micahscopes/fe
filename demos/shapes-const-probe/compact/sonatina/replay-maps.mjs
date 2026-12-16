// Generate a single browser check from the same portable IR tested in Wasm.
import {execFileSync} from 'node:child_process'
import {join} from 'node:path'
import {fileURLToPath} from 'node:url'

const [dir,record,checked]=process.argv.slice(2)
if (!dir || !record || !checked) throw Error('Expected OUT EMIT_RECORD EMIT_CHECKED')
const script=name=>fileURLToPath(new URL(name,import.meta.url))
const run=(exe,args)=>execFileSync(exe,args,{encoding:'utf8'})
process.stderr.write(run(process.execPath,[script('check-portable.mjs'),dir]))
const checks=[]
for (const [source,emitter,entries] of [
    ['fault',checked,['add_first','index_first']],
    ['ordered',checked,['checked_pair']],
    ['objects',record,['borrowed_pair','loop_pair','unrolled_pair']],
    ['sona_butterfly',record,['nt_pair']],
    ['sona_transform',checked,['nt_bush']],
]) {
    for (const entry of entries) {
        const file=join(dir,entry+'.wgsl')
        run(emitter,[join(dir,source+'.wasm.sona'),file,entry])
        const fn=run(process.execPath,[script('browser-map.mjs'),entry,file])
        checks.push(entry+': await ('+fn+')()')
    }
}
console.log('async()=>({'+checks.join(',\n')+'})')
