// Standalone test harness only. Keep the diagnostic WebGPU runner out of
// the application bundle. All graph geometry and navigation come from Fe.
import {readFileSync, writeFileSync} from 'node:fs'
import {join} from 'node:path'
import {createHash} from 'node:crypto'
const [dir,destination]=process.argv.slice(2)
const local=name=>readFileSync(new URL(name,import.meta.url),'utf8')
const artifact=name=>readFileSync(join(dir,name))
const {module:wasm}=JSON.parse(artifact('shapes_const_compact.manifest.json'))
const bytes=artifact(wasm.file)
if(createHash('sha256').update(bytes).digest('hex')!==wasm.sha256) throw Error('Wasm digest mismatch')
const inputs={base:artifact('b65536.wgsl').toString(),cached:artifact('cached.wgsl').toString(),winner:artifact('win65536.wgsl').toString(),tile:artifact('cachedWin.wgsl').toString(),wasm:bytes.toString('base64')}
const script=[local('launch.js'),'const assets='+JSON.stringify(inputs),local('preview.js')].join('\n')
if(/<\/script/i.test(script)) throw Error('unexpected closing tag')
writeFileSync(destination,local('preview.html').replace('<!-- runner -->',()=>'<script type="module">'+script+'</script>'))
