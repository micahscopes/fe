import {completion} from './reply.mjs'
import {wordBinding} from '../../webidl-catalog/word-binding.mjs'
// Generate an external timing probe. Retain the generated host, the Fe
// ordering of the profiles and every publication and fault check.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {createHash} from 'node:crypto'

const [baseline,alternative,shared,mode]=process.argv.slice(2)
assert.ok([undefined,'crossed','repeat','wasm'].includes(mode))
const local=name=>readFileSync(new URL(name,import.meta.url),'utf8')
const sha=bytes=>createHash('sha256').update(bytes).digest('hex')
const profile=JSON.parse(local('snapshot-profile.json'))
const host=local('gpu-host.js')
// Historical snapshots used the scalar log. Supply their matching
// client to reproduce the archived comparisons without changing the app.
let runner=process.env.FE_PROFILE_CLIENT
    ?readFileSync(process.env.FE_PROFILE_CLIENT,'utf8'):local('launch.js')
const hashes={host:sha(host),client:sha(runner)}
function instrument(where,extra){
    assert.equal(runner.split(where).length,2,where)
    runner=runner.replace(where,()=>extra+'\n'+where)
}
instrument('device=await host.GPUAdapter_requestDevice(adapter)',
    'trial.adapter=[adapter.info.vendor,adapter.info.architecture]')
instrument('let queueState=base',`
    const started=performance.now(), maps=[], checks=[], inputs=[], trace=[]
    if(product)throw Error('Unexpected product')
    trial.traces[option.value]=trace`)
const generated=runner.includes('wordPort(')
if(generated){
    instrument('item.data=port.browser_input(', 'const began=performance.now()')
    instrument("if(words.length)throw Error('Invalid input.')", 'inputs.push(performance.now()-began)')
}else{
    instrument('if(fe.browser_input(vector)!==n', 'const began=performance.now()')
    instrument(runner.includes('receive_input(')?'}finally{pendingInput=undefined}':'item.data=Uint32Array.from(words)',
        'inputs.push(performance.now()-began)')
}
instrument(runner.includes('port.readback(')?'const submit=()=>':'host.GPUQueue_submit(', 'const submitted=performance.now()')
instrument('let fault=0xffffffff', 'maps.push(performance.now()-submitted)')
instrument('verified=1', 'if(publication)checks.push(performance.now()-checkedAt)')
instrument('if(publication){', 'const checkedAt=performance.now()')
instrument('previous=await launch(id,', 'trace.push([start,width,id,extent,src,dst,radix,publish])')
instrument('setup[option.value]=', 'trial.timings[option.value]={ms:performance.now()-started,maps,checks,inputs}')
const common={}
for(const [key,file] of Object.entries({cached:'cached4',winner:'win65536',tile:'cachedWin'})){
    common[key]=readFileSync(join(shared,file+'.wgsl'),'utf8')
    hashes[key]=sha(common[key])
}
assert.equal(hashes.cached,profile.hashes.cached4)
async function variant(dir,index){
    const wasm=readFileSync(join(dir,'shapes_const_compact.wasm'))
    const base=readFileSync(join(mode?baseline:dir,'b65536.wgsl'),'utf8')
    const words=[]
    const {instance:{exports:fe}}=await WebAssembly.instantiate(wasm,{env:{receive_input(){throw Error('Unexpected input vector')},
        __fe_revert(){throw Error('Fe trap')},sys_wasm_log_u64:x=>words.push(Number(x))
    }})
    assert.equal(WebAssembly.Module.imports(new WebAssembly.Module(wasm)).some(x=>x.name==='receive_input'),
        generated||runner.includes('receive_input('),'Use the matching FE_PROFILE_CLIENT')
    assert.equal(fe.web_tiles(),4)
    fe.explorer_page()
    const options=[...String.fromCharCode(...words).matchAll(/<option data-entry='([a-z_]+)' value='([^']+)'>/g)]
        .map(([,entry,value])=>({dataset:{entry},value}))
    const grouped=runner.includes('assets.active_private')
    assert.equal(options.length,runner.includes('assets.prefix_setup')?10:runner.includes('assets.axis_setup')?9:runner.includes('assets.register_setup')?8:grouped?7:5)
    if(grouped && index===0){
        for(const kind of ['axis','prefix'])if(runner.includes('assets.'+kind+'_setup')){
            common[kind+'_setup']=readFileSync(join(shared,kind+'_setup.wgsl'),'utf8')
            const word=Number(common[kind+'_setup'].match(/dispatch\(array<Layer, 16>.*?, (\d+)u\);/)?.[1])
            const cut=word>>>28
            assert.ok([6,8,10].includes(cut))
            for(const [key,start] of [[kind+'_first',0],[kind+'_second',cut]])
                common[key]=readFileSync(join(shared,kind==='prefix'&&!start?'snapshot_'+cut+'.wgsl':'axis_'+cut+'_'+start+'.wgsl'),'utf8')
            for(const key of [kind+'_setup',kind+'_first',kind+'_second'])hashes[key]=sha(common[key])
        }
        if(runner.includes('assets.register_setup'))for(const key of ['register_setup','register_round']){
            common[key]=readFileSync(join(shared,key+'.wgsl'),'utf8')
            hashes[key]=sha(common[key])
        }
        for(const key of ['active_private','active_visible','active_private_round','active_visible_round']){
            common[key]=readFileSync(join(shared,key+'.wgsl'),'utf8')
            hashes[key]=sha(common[key])
        }
    }
    words.length=0
    const count=fe.snapshot_launches(fe.snapshot_choice(256))
    assert.equal(count,4)
    const trained=Array.from({length:count},(_,i)=>words[3+4*i])
    if(generated){
        const source=wordBinding(wasm,JSON.parse(readFileSync(join(dir,'shapes_const_compact.manifest.json'))),'browser_input',completion)
        if(index===0)runner=source+'\n'+runner
        else assert.ok(runner.startsWith(source))
    }
    hashes[index]={wasm:sha(wasm),base:sha(base)}
    return {wasm:wasm.toString('base64'),base,options,trained}
}
const variants=[await variant(baseline,0),await variant(mode==='repeat'?baseline:alternative,1)]
assert.deepEqual(variants[0].options,variants[1].options)
assert.deepEqual(variants[0].trained,variants[1].trained)
// Historical measurements pin the original spelling of this helper.
// Keep the actual bytes in the run hashes. Only the extracted setup
// function's identifier changed when browser profile IDs were added.
assert.equal(sha(variants[0].base.replaceAll(/\bfixed_schedule\b/g,'browser_schedule')),
    profile.hashes.b65536)
if(!mode)assert.notEqual(hashes[0].base,hashes[1].base)
if(mode==='wasm')assert.notEqual(hashes[0].wasm,hashes[1].wasm)
console.log(`async (rounds=12)=>{
${host}
let trial
${runner}
const common=${JSON.stringify(common)},variants=${JSON.stringify(variants)}
if(${mode==='crossed'}){
    trial={timings:{},traces:{}}
    try{await runProfiles({...common,...variants[1]},variants[1].options)}
    catch(e){
        if(e.message==='Fe rejected the GPU schedule.'&&trial.traces['cached@exposed']?.length===0)
            return {hashes:${JSON.stringify(hashes)},error:e.message,launched:0}
        throw e
    }
    throw Error('Accepted stale shader')
}
const samples=[],receipts=[]
for(let round=0;round<=rounds;round++){
    for(const index of round%2?[1,0]:[0,1]){
        const variant=variants[index]
        trial={timings:{},traces:{}}
        const t=performance.now()
        const {setup}=await runProfiles({...common,...variant},variant.options)
        const total=performance.now()-t
        const key='cached@exposed',timing=trial.timings[key]
        if(trial.adapter.join('/')!=='amd/rdna-3'||Object.keys(setup).length!==variant.options.length||
            timing.maps.length!==13||timing.checks.length!==6||timing.inputs.length!==3)throw Error('Incomplete replay')
        const equal=setup[key].steps.join()===variant.trained.join()
        if(equal!==(Boolean(index)&&${!mode}))throw Error('Wrong variant')
        const ordered=items=>Object.fromEntries(variant.options.map(({value})=>[value,items[value]]))
        const receipt={setup:ordered(setup),traces:ordered(trial.traces)}
        if(!round)receipts.push(receipt)
        else if(JSON.stringify(receipt)!==JSON.stringify(receipts[index]))throw Error('Trace drift')
        samples.push({round,index,total,...timing})
    }
}
return {mode:${JSON.stringify(mode||'schedule')},hashes:${JSON.stringify(hashes)},adapter:trial.adapter,receipts,samples}
}`)
