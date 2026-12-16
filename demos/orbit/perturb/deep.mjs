// Export the original home preset from the Fe camera. No test oracle,
// browser-side orbit arithmetic or reference shader goes into this page.
import {readFileSync,writeFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {join} from 'node:path'
import {deepInputBinding} from '../../webidl-catalog/input.mjs'
import {animationBinding} from '../../webidl-catalog/animation.mjs'
import {wordBinding} from '../../webidl-catalog/word-binding.mjs'
import {retryBinding} from './retry.mjs'
import {completion} from './reply.mjs'
import {home,component,round} from './home-oracle.mjs'
const dir=process.argv[2]
const local=name=>readFileSync(new URL(name,import.meta.url),'utf8')
const {budget,re,im,zoomBits}=await home(dir)
const preset=[budget,zoomBits,...component(round(re)),...component(round(im))]
const wasm=readFileSync(join(dir,'perturb_reference.wasm'))
const manifest=JSON.parse(readFileSync(join(dir,'perturb_reference.manifest.json')))
const selectable=process.argv.includes('--switch')
const distance=process.argv.includes('--distance')
const opening=distance||process.argv.includes('--opening')
const code=readFileSync(join(dir,distance?'explorer_distance.wgsl':opening?'explorer_opened.wgsl':'explorer_preview.wgsl'),'utf8')
const camera=readFileSync(join(dir,'orbit_camera.wasm'))
const cameraManifest=JSON.parse(readFileSync(join(dir,'orbit_camera.manifest.json')))
// A captured frame is specific to the home preset, palette and grid.
const png=!distance&&process.argv[3]&&process.argv[3]!=='--opening'?readFileSync(process.argv[3]):null
if(png&&createHash('sha256').update(png).digest('hex')!=='10b1db7b77c0cc9b1bce63136374fcd2fbee4e20178fdd533d6cab7964178d23')
    throw Error('Unexpected home preview')
const alternate=selectable?readFileSync(join(dir,'explorer_distance.wgsl'),'utf8'):null
const preview=selectable?readFileSync(join(dir,'distance.png')):null
if(preview&&createHash('sha256').update(preview).digest('hex')!=='95aee2d2cd079588b9f78a1fd01be8a82602e828996642a91bb2cbf4a9e35502')
    throw Error('Unexpected distance preview')
const image=bytes=>JSON.stringify(bytes?'data:image/png;base64,'+bytes.toString('base64'):null)
const repair=process.argv.includes('--repair')?readFileSync(join(dir,'orbit_repair.wgsl'),'utf8'):null
const tiles=process.argv.includes('--tiles')?['orbit_region','child-4'].map(name=>{
    const bytes=readFileSync(join(dir,name+'.wgsl'))
    const file=name+'-'+createHash('sha256').update(bytes).digest('hex').slice(0,16)+'.wgsl'
    writeFileSync(join(dir,file),bytes)
    return file
}):null
const load=`${animationBinding(camera,cameraManifest)}
${deepInputBinding(cameraManifest)}
const cameraBytes=Uint8Array.from(atob('${camera.toString('base64')}'),c=>c.charCodeAt(0))
${local('../../shapes-const-probe/compact/gpu-host.js')}
${wordBinding(wasm,manifest,'explorer_frame',completion)}
${retryBinding(manifest)}
${local('frame.js')}
${local('ordered.js')}
${local('tiles.js')}
const preset=${JSON.stringify(preset)}
const selectable=${selectable}
const distanceMode=selectable&&new URLSearchParams(location.search).get('shade')==='distance'
const startup=distanceMode?${image(preview)}:${image(png)}
const shader=distanceMode?${JSON.stringify(alternate)}:${JSON.stringify(code)}
const create=()=>openOrbit(Uint8Array.from(atob('${wasm.toString('base64')}'),c=>c.charCodeAt(0)),shader,[],true,distanceMode||${opening},${JSON.stringify(repair)},distanceMode?null:${JSON.stringify(tiles)})`
console.log(local('deep.html').replace('/* LOAD */',()=>load))
