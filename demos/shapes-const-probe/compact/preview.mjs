import {subscribeEvents} from '../../webidl-catalog/subscriptions.mjs'
import {completion} from './reply.mjs'
import {wordBinding} from '../../webidl-catalog/word-binding.mjs'
// Standalone test harness only. Keep the diagnostic WebGPU runner out of
// the application bundle. All graph geometry and navigation come from Fe.
import {readFileSync, writeFileSync} from 'node:fs'
import {join} from 'node:path'
import {createHash} from 'node:crypto'
const [dir,destination]=process.argv.slice(2)
const local=name=>readFileSync(new URL(name,import.meta.url),'utf8')
const artifact=name=>readFileSync(join(dir,name))
const manifest=JSON.parse(artifact('shapes_const_compact.manifest.json'))
const {module:wasm}=manifest
const bytes=artifact(wasm.file)
if(createHash('sha256').update(bytes).digest('hex')!==wasm.sha256) throw Error('Wasm digest mismatch')
// Render static controls once using the very same Wasm shipped to the browser.
const words=[]
const {instance:{exports:fe}}=await WebAssembly.instantiate(bytes,{env:{receive_input(){throw Error('Unexpected input vector')},
    __fe_revert(){throw Error('Fe rejected the page')},
    sys_wasm_log_u64(x){
        if(x<0n||x>0xffffffffn||words.length>=16384)throw Error('Invalid page data')
        words.push(Number(x))
    }
}})
// Capture only the operations selected by the Fe WebIDL declarations.
// Bind the prototype methods once, preserving the browser's receiver check.
fe.explorer_methods()
const fields=String.fromCharCode(...words).split('\0')
if(fields.pop()!==''||fields.length!==8||fields.some(x=>!/^[_A-Za-z][_A-Za-z0-9]*$/.test(x)))
    throw Error('Invalid browser method table')
const methods=[]
for(let i=0;i<fields.length;i+=2){
    const [receiver,method]=fields.slice(i,i+2)
    methods.push('Function.prototype.call.bind('+receiver+'.prototype.'+method+')')
}
const browser='const browser=['+methods.join(',')+']'
words.length=0
const count=fe.explorer_page()
if(words.some(x=>x<32||x>126))throw Error('Invalid page text')
const page=String.fromCharCode(...words)
const controls=[...page.matchAll(/<option data-entry='([a-z_]+)' value='([^']+)'>/g)]
if(!count||controls.length!==count||new Set(controls.map(x=>x[2])).size!==count)
    throw Error('Missing or duplicate profile')
const commands=new Set()
for(const [,entry] of controls){
    words.length=0
    const passes=fe[entry](0,-1,0,0xdeadbeef)>>>0
    if(!passes||passes>16||words.length!==3||(fe.shader_pair(words[0])>>>0)>6||
        commands.has(words[0]))throw Error('Invalid profile '+entry)
    commands.add(words[0])
}
const tiles=fe.web_tiles()
if(![1,2,4].includes(tiles))throw Error('Unsupported cooperative layout')
const cached=artifact(tiles===1?'cached.wgsl':'cached'+tiles+'.wgsl').toString()
if(!cached.includes('@workgroup_size('+64*tiles+')'))throw Error('Wrong tile shader')
const inputs={base:artifact('b65536.wgsl').toString(),cached,winner:artifact('win65536.wgsl').toString(),tile:artifact('cachedWin.wgsl').toString(),wasm:bytes.toString('base64')}
for(const key of ['active_private','active_visible']){
    inputs[key]=artifact(key+'.wgsl').toString()
    inputs[key+'_round']=artifact(key+'_round.wgsl').toString()
    // Equal pass widths do not imply equal trees. Check the complete
    // private layer table and its cooperative projection before packing.
    const pair=key==='active_private'?2:3
    const command=[...commands].find(id=>fe.shader_pair(id)===pair)
    const stage=inputs[key].split('\n').find(line=>line.includes('dispatch(array<Layer, 16>('))
    const layers=[...(stage||'').matchAll(/Layer\((\d+)u, (\d+)u, (\d+)u, (\d+)u\)/g)]
    const schedule=Number(stage?.match(/, (\d+)u\);$/)?.[1])
    const tables=[...inputs[key+'_round'].matchAll(/array<u32, 16>\(([^)]*)\)/g)]
    const masks=tables[0]?.[1].split(', ').map(x=>Number(x.slice(0,-1)))
    if(!command||!schedule||layers.length!==16||tables.length!==1||masks.length!==16)
        throw Error('Incomplete profile '+key)
    for(let i=0;i<16;i++){
        const [prefix,suffix,before,after]=layers[i].slice(1).map(Number)
        const field=n=>fe.graph_word(command,schedule,i,0,n)>>>0
        if(prefix!==2**i||suffix!==2**(16-i)||before!==field(11)||after!==field(12)||
            masks[i]!==prefix-before+(suffix-after)*prefix)
            throw Error('Stale association for '+key+' at layer '+i)
    }
    if(!inputs[key+'_round'].includes('@workgroup_size('+64*tiles+')'))
        throw Error('Wrong cooperative layout for '+key)
}
// The setup receipt carries digit width, round count and occupancy.
// Check it against both the selected Wasm launch and exact tile artifact.
const gridID=[...commands].find(id=>fe.shader_pair(id)===4)
inputs.register_setup=artifact('register_setup.wgsl').toString()
inputs.register_round=artifact('register_round.wgsl').toString()
const gridWord=Number(inputs.register_setup.match(/dispatch\(array<Layer, 16>.*?, (\d+)u\);/)?.[1])
const columns=(gridWord>>>8)&255
if(!gridID||![1,2,4].includes(columns)||gridWord!==0x88040002+256*columns||
    inputs.register_round!==artifact('register_'+columns+'.wgsl').toString()||
    !inputs.register_round.includes('@workgroup_size('+64*columns+')')||
    !inputs.register_round.includes('fn register_round('))
    throw Error('Stale register geometry')
for(let i=0;i<2;i++){
    words.length=0
    if(fe.register_private(gridWord,i,0,0xdeadbeef)!==2||
        words.join()!==[8*i,8,1,256/columns,i,1-i,0,2*i].join())
        throw Error('Stale register plan')
}
// The generator may number local vN temporaries differently. Preserve
// every use and alias while verifying the calibrated shader bodies.
const gridProfile=JSON.parse(local('register-profile.json'))
words.length=0
if(fe.draw_graph(gridID,gridWord,8,137)!==0)throw Error('Missing register graph')
const rows=[...String.fromCharCode(...words).matchAll(/<tr( aria-current='true')?><th>([124])<\/th><td>8 \+ 8<\/td><td>(\d+)<\/td>/g)]
if(gridProfile.vendor!=='amd'||gridProfile.architecture!=='rdna-3'||gridProfile.points!==65536||
    rows.length!==3||gridProfile.rows.length!==3)throw Error('Incomplete register prices')
const prices=gridProfile.rows.map(({columns:t,alpha256,ns},i)=>{
    const ids=new Map()
    const source=artifact('register_'+t+'.wgsl').toString().replace(/\bv\d+\b/g,key=>{
        if(!ids.has(key))ids.set(key,'v'+ids.size)
        return ids.get(key)
    })
    if(t!==2**i||t!==Number(rows[i][2])||!!rows[i][1] !== (t===columns)||
        createHash('sha256').update(source).digest('hex')!==alpha256||
        ns.length!==36||ns.some(n=>!Number.isSafeInteger(n)||n<=0))
        throw Error('Stale register measurements')
    const sorted=ns.slice().sort((a,b)=>a-b)
    const shown=Number(rows[i][3])
    if(Math.abs(2*shown-sorted[17]-sorted[18])>1)throw Error('Wrong register median')
    return shown
})
if(columns!==2**prices.indexOf(Math.min(...prices)))throw Error('Wrong register choice')
// Bind the ordered pair of specialized shaders to its actual calibration.
// A different pass tag, root expression or scratch layout invalidates it.
for(const key of ['axis','prefix']){
    const saved=key==='prefix'
    const axisID=[...commands].find(id=>fe.shader_pair(id)===(saved?6:5))
    inputs[key+'_setup']=artifact(key+'_setup.wgsl').toString()
    const axisWord=Number(inputs[key+'_setup'].match(/dispatch\(array<Layer, 16>.*?, (\d+)u\);/)?.[1])
    const cut=axisWord>>>28
    const axisProfile=JSON.parse(local(key+'-profile.json'))
    words.length=0
    if(!axisID||fe.draw_graph(axisID,axisWord,cut,137)!==0||axisProfile.vendor!=='amd'||
       axisProfile.architecture!=='rdna-3'||axisProfile.points!==65536||axisProfile.rows.length!==(saved?4:3))
        throw Error('Stale axis plan')
    const graph=String.fromCharCode(...words)
    const axisRows=[...graph.matchAll(/<tr( aria-current='true')?><th>(\d+) \+ (\d+)<\/th><td>(\d+) &times; (\d+)<\/td><td>(\d+)<\/td>/g)]
    if(axisRows.length!==3)throw Error('Missing axis costs')
    const axisPrices=axisProfile.rows.map(({cut:split,alpha256,ns},i)=>{
        const control=i===3
        const row=axisRows[i]
        if(control){
            if(split!==0||!graph.includes('<th>1 + 7 + 1 + 7</th><td>Cut</td><td>'))throw Error('Missing cut')
        }else if(split!==6+2*i||!!row[1] !== (split===cut)||
                 row.slice(2,6).map(Number).join()!==[split,16-split,2**split,2**(16-split)].join())
            throw Error('Invalid split')
        if(ns.length!==36||ns.some(n=>!Number.isSafeInteger(n)||n<=0))throw Error('Invalid axis calibration')
        const sorted=ns.slice().sort((a,b)=>a-b)
        const price=Number(control?graph.match(/<td>Cut<\/td><td>(\d+)<\/td>/)?.[1]:row[6])
        if(!price||Math.abs(2*price-sorted[17]-sorted[18])>1)throw Error('Wrong axis median')
        for(const [pass,start] of [0,split].entries()){
            const code=artifact(control?(pass?'active_visible_round.wgsl':'active_visible.wgsl'):
                saved&&!pass?'snapshot_'+split+'.wgsl':'axis_'+split+'_'+start+'.wgsl').toString()
            const ids=new Map()
            const normalized=code.replace(/\bv\d+\b/g,key=>{
                if(!ids.has(key))ids.set(key,'v'+ids.size)
                return ids.get(key)
            })
            if(createHash('sha256').update(normalized).digest('hex')!==alpha256[pass])
                throw Error('Stale axis shader')
            if(split===cut)inputs[key+(pass?'_second':'_first')]=code
        }
        return price
    })
    if(cut!==6+2*axisPrices.indexOf(Math.min(...axisPrices))||
        axisWord!==cut*2**28+(16-cut)*2**24+(1024>>cut)*65536+(1024>>(16-cut))*256+(saved?0x82:2))
        throw Error('Wrong axis choice')
    for(const i of [0,1]){
        words.length=0
        if((saved?fe.saved_snapshot:fe.axis_private)(axisWord,i,0,0xdeadbeef)!==2||
            words.join()!==[i*cut,i?16-cut:cut,1+i,64,i,1-i,0,saved&&!i?4:2*i].join())
            throw Error('Stale axis descriptor')
    }
}
// The Wasm planner and the GPU specialization must name the same winner.
// Compare the complete shader, permitting only the generated function name.
const index=fe.product_choice()
const names=['poly_cc','poly_mc','poly_cm','poly_mm']
const profile=JSON.parse(local('product-profile.json'))
if(profile.products!==65||profile.points!==16||profile.rows.length!==names.length||
   profile.vendor!=='amd'||profile.architecture!=='rdna-3')throw Error('Wrong product experiment')
const medians=profile.rows.map(({name,sha256,ns},i)=>{
    if(name!==names[i]||ns.length!==20||ns.some(n=>!Number.isSafeInteger(n)||n<=0||n>0xffffffff))
        throw Error('Incomplete product measurements')
    if(createHash('sha256').update(artifact(name+'.wgsl')).digest('hex')!==sha256)
        throw Error('Remeasure changed shader '+name)
    const sorted=ns.slice().sort((a,b)=>a-b)
    return Math.round((sorted[9]+sorted[10])/2)
})
const displayed=Array.from(page.matchAll(/data-product-ns='(\d+)'/g),m=>Number(m[1]))
if(displayed.length!==medians.length||medians.some((ns,i)=>ns!==displayed[i]))
    throw Error('Stale Fe product timing')
if(index!==medians.indexOf(Math.min(...medians)))throw Error('Wrong measured winner')
const name=names[index]
if(!name)throw Error('Incomplete product profile')
const source=artifact('poly_selected.wgsl').toString()
if(source.replaceAll('poly_selected',name)!==artifact(name+'.wgsl').toString())
    throw Error('Product shader does not match Fe selection')
inputs.product={index,source}
const host=local('gpu-host.js'),client=local('launch.js')
const bridge=wordBinding(bytes,manifest,'browser_input',completion)
const requested=new Set(Array.from((client+'\n'+bridge).matchAll(/\bhost\.(\w+)\(/g), m=>m[1]))
const provided=new Set(Array.from(host.matchAll(/((?:GPU|Navigator)\w+):\((?:self,)?\.\.\.args/g), m=>m[1]))
if(!requested.size||requested.size!==provided.size||[...requested].some(name=>!provided.has(name)))
    throw Error('Regenerate the WebGPU host for this client')
const script=[browser,host,bridge,client,subscribeEvents,'const assets='+JSON.stringify(inputs),local('preview.js')].join('\n')
if(/<\/script/i.test(script)) throw Error('unexpected closing tag')
writeFileSync(destination,local('preview.html').replace('<!-- controls -->',()=>page).replace('<!-- runner -->',()=>'<script type="module">'+script+'</script>'))
