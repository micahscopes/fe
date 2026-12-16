import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'

function retrySide(){
    const host=workerHost()
    let fe
    const colours=new Map(),samples=new Map()
    const unexpected=()=>{throw Error('Unexpected Fe retry effect')}
    self.onmessageerror=()=>host.reply(null)
    self.onmessage=({data:{module,ticket,epoch,view,index,repairView}})=>{
        if(!fe){
            fe=new WebAssembly.Instance(module,{env:{
                __fe_revert:unexpected,receive_input:unexpected,sys_wasm_log_u64:unexpected,
            }}).exports
        }
        if(index===-1){
            const lab=new Uint32Array(view.length),rgba=new Uint32Array(view.length)
            if(colours.size>32768)colours.clear()
            if(samples.size>65536)samples.clear()
            const inside=fe.explorer_lab(0)>>>0
            for(let i=0;i<view.length;i++){
                const sample=repairView?fe.explorer_retry(...repairView,view[i])>>>0:view[i]
                if(sample===0xffffffff){
                    if(repairView)throw Error('Unresolved explorer pixel '+view[i])
                    continue
                }
                let pixel=sample===0?inside:samples.get(sample)
                if(pixel===undefined){
                    pixel=fe.explorer_lab(sample)>>>0
                    samples.set(sample,pixel)
                }
                lab[i]=pixel
                if(!colours.has(pixel))colours.set(pixel,fe.explorer_display(pixel)>>>0)
                rgba[i]=colours.get(pixel)
            }
            host.reply({ticket,epoch,index,lab,rgba})
            return
        }
        const count=fe.explorer_retry(...view,index)>>>0
        host.reply({ticket,epoch,index,count})
    }
}

// One private module instance per renderer. Terminating it interrupts
// synchronous Wasm without sharing memory with the presentation thread.
function retryPort(module){
    const host=workerHost()
    let endpoint,pending,serial=0n
    function stop(message='Superseded'){
        const job=pending
        pending=undefined
        if(endpoint)host.close(endpoint)
        endpoint=undefined
        job?.reject(Error(message))
    }
    function run(view,index,epoch,repairView){
        if(pending)stop()
        const first=!endpoint
        if(first){
            const worker=endpoint=host.open(workerHost.toString()+'\n('+retrySide.toString()+')()')
            worker.onerror=worker.onmessageerror=()=>{
                if(worker===endpoint)stop('Fe retry worker failed')
            }
            worker.onmessage=({data})=>{
                if(worker!==endpoint)return
                const job=pending
                if(!job||data?.ticket!==job.ticket||data.epoch!==job.epoch||data.index!==job.index||
                    (job.index===-1?
                        ![data.lab,data.rgba].every(x=>x instanceof Uint32Array&&x.length===job.view.length):
                        !Number.isInteger(data.count)||data.count<0||data.count>0xffffffff)){
                    stop('Invalid retry reply')
                    return
                }
                pending=undefined
                job.resolve(job.index===-1?{lab:data.lab,rgba:data.rgba}:data.count)
            }
        }
        const ticket=++serial
        return new Promise((resolve,reject)=>{
            pending={resolve,reject,ticket,epoch,index,view}
            try{host.send(endpoint,{module:first?module:undefined,ticket,epoch,view,index,repairView})}
            catch{stop('Fe retry submission failed')}
        })
    }
    return {run,stop,cancel(view){if(pending?.view===view)stop()}}
}

export function retryBinding(manifest){
    const entries=manifest.exports.filter(e=>e.name==='explorer_retry')
    assert.equal(entries.length,1)
    const [entry]=entries
    assert.equal(entry.kind,'function')
    assert.deepEqual(entry.params.map(p=>p.name),['side','steps','zoom','a','b','c','d','e','f','g','h','i'])
    for(const p of entry.params)assert.deepEqual([p.type,p.wasm],['u32',['i32']])
    assert.deepEqual(entry.result,{type:'u32',wasm:['i32']})
    for(const [name,param] of [['explorer_lab','sample'],['explorer_display','pixel']]){
        const rows=manifest.exports.filter(e=>e.name===name)
        assert.equal(rows.length,1)
        assert.equal(rows[0].kind,'function')
        assert.deepEqual(rows[0].params.map(p=>[p.name,p.type,p.wasm]),[[param,'u32',['i32']]])
        assert.deepEqual(rows[0].result,{type:'u32',wasm:['i32']})
    }
    const host=readFileSync(new URL('../../webidl-catalog/worker-host.js',import.meta.url),'utf8')
    return [host,retrySide,retryPort].join('\n')
}
