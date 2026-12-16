import {inputBinding} from '../../webidl-catalog/input.mjs'
import {animationBinding} from '../../webidl-catalog/animation.mjs'
import {completion} from './reply.mjs'
import {wordBinding} from '../../webidl-catalog/word-binding.mjs'
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {join} from 'node:path'
const [dir]=process.argv.slice(2)
const local=f=>readFileSync(new URL(f,import.meta.url),'utf8')
const bytes=readFileSync(join(dir,'perturb_reference.wasm'))
const manifest=JSON.parse(readFileSync(join(dir,'perturb_reference.manifest.json')))
const wasm=bytes.toString('base64')
const shader=readFileSync(join(dir,'orbit_pixels.wgsl'),'utf8')
const preview=['horizontal','vertical','fade'].map(name=>readFileSync(join(dir,'orbit_'+name+'.wgsl'),'utf8'))
const start=`${local('../../shapes-const-probe/compact/gpu-host.js')}
${wordBinding(bytes,manifest,'orbit_frame',completion)}
${local('frame.js')}
const orbit=await openOrbit(Uint8Array.from(atob('${wasm}'),c=>c.charCodeAt(0)),${JSON.stringify(shader)},${JSON.stringify(preview)},${process.argv[3]==='page'})`
if(process.argv[3]==='page') {
    const module=readFileSync(join(dir,'orbit_camera.wasm'))
    const cameraManifest=JSON.parse(readFileSync(join(dir,'orbit_camera.manifest.json')))
    const binding=animationBinding(module,cameraManifest)+'\n'+inputBinding(cameraManifest)
    const camera=module.toString('base64')
    const load=`${binding}
    const clock=animationPort(window,()=>camera,()=>revision)
    const {instance:{exports:camera}}=await WebAssembly.instantiate(
        Uint8Array.from(atob('${camera}'),c=>c.charCodeAt(0)),
        {env:{...clock.imports,__fe_revert(){throw Error('Fe camera rejected the request')}}})
${start}`
    // Optional exact capture of the default Fe frame. Keep it out of the
    // render buffers and never show it in place of a restored camera.
    let startup=''
    if(process.argv[4]){
        const png=readFileSync(process.argv[4])
        if(createHash('sha256').update(png).digest('hex')!=='5297ea76f82b5a1e4c4ae48aa0c56379e7dae4221a51987b4cd584fad78e776f')
            throw Error('Unexpected Orbit startup frame')
        startup=`<script>
if(!new URLSearchParams(location.hash.slice(1)).has('orbit'))
    document.querySelector('canvas').style.backgroundImage='url(data:image/png;base64,${png.toString('base64')})'
</script>`
    }
    console.log(local('page.html').replace('<!-- STARTUP -->',()=>startup).replace('/* LOAD */',()=>load).replace('/* CONTROLS */',()=>local('controls.js')))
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
