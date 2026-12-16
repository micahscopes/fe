import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {join} from 'node:path'
const [dir]=process.argv.slice(2)
const local=f=>readFileSync(new URL(f,import.meta.url),'utf8')
const wasm=readFileSync(join(dir,'perturb_reference.wasm')).toString('base64')
const shader=readFileSync(join(dir,'orbit_pixels.wgsl'),'utf8')
const start=`${local('../../shapes-const-probe/compact/gpu-host.js')}
${local('frame.js')}
const orbit=await openOrbit(Uint8Array.from(atob('${wasm}'),c=>c.charCodeAt(0)),${JSON.stringify(shader)})`
if(process.argv[3]==='page') {
    console.log(local('page.html').replace('/* LOAD */',()=>start).replace('/* CONTROLS */',()=>local('controls.js')))
    process.exitCode=0
} else {
const expected=JSON.parse(local('../site/expected.json'))
const digest=key=>createHash('sha256').update(new Uint8Array(Uint32Array.from(expected[key]).buffer)).digest('hex')
console.log(`async()=>{
const fixture=${JSON.stringify(['counts','colours'].map(digest))}
${start}
try {
${local('check.js')}
} finally { orbit.close() }
}`)
}
