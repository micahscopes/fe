// Browser diagnostic only. The two workers share a request channel.
// The CPU worker computes an independent oracle while the device runs.
// The GPU worker uses the existing Fe schedule and returns owned copies.
async function checkWorkers(shader) {
    const urls=[], workers=[]
    function spawn(source) {
        const url=URL.createObjectURL(new Blob([source],{type:'text/javascript'}))
        urls.push(url)
        const worker=new Worker(url)
        workers.push(worker)
        return worker
    }
    function cpuSide({data:{port,n}}) {
        const requests=new Map(), complete=[]
        port.onmessage=({data:{id,result,snapshot,steps,vendor,architecture}})=>{
            const pending=requests.get(id)
            if(!pending || result.length!==n || !!snapshot!==pending.observe)
                throw Error('unexpected reply '+id)
            if(snapshot && snapshot.length!==n) throw Error('incomplete snapshot')
            const p=2013265921
            for(let i=0;i<n;i++) {
                if(result[i]!==pending.expected[i]) throw Error('coefficient '+i)
                if(snapshot) {
                    const a=pending.original[i>>1]%p, b=pending.original[(i>>1)+n/2]%p
                    if(snapshot[i]!==((i&1)?(a+p-b)%p:(a+b)%p)) throw Error('snapshot '+i)
                }
            }
            requests.delete(id)
            complete.push({id,steps,vendor,architecture,words:result.length,snapshot:snapshot?.length??0})
            if(!requests.size) postMessage(complete)
        }
        for(const id of [1,2]) {
            const input=Uint32Array.from({length:n},(_,i)=>Math.imul(i+id,2654435761))
            const original=input.slice(), observe=id===2
            port.postMessage({id,input,observe},[input.buffer])
            if(input.byteLength) throw Error('input retained')
            requests.set(id,{observe,original,expected:reference(original)})
        }
    }
    function gpuSide({data:{port,shader,n}}) {
        let pending=Promise.resolve()
        port.onmessage=({data:{id,input,observe}})=>{
            pending=pending.then(async()=>{
                const name=observe?'b65536@exposed':'b65536@measured'
                const log=await check({[name]:shader},n,0,false,true,{input})
                const {vendor,architecture,result,snapshot}=log
                const transfer=[result.buffer]
                if(snapshot) transfer.push(snapshot.buffer)
                port.postMessage({id,vendor,architecture,result,snapshot,steps:log.setup[name].steps},transfer)
                if(transfer.some(buffer=>buffer.byteLength)) throw Error('output retained')
            }).catch(e=>postMessage({error:String(e)}))
        }
    }
    let timer
    try {
        const cpu=spawn(reference.toString()+'\nonmessage='+cpuSide.toString())
        const gpu=spawn(check.toString()+'\nonmessage='+gpuSide.toString())
        const {port1,port2}=new MessageChannel(), n=65536
        return await new Promise((resolve,reject)=>{
            timer=setTimeout(()=>reject(Error('worker timeout')),30000)
            for(const worker of workers) worker.onerror=e=>reject(Error(e.message))
            cpu.onmessage=e=>resolve(e.data)
            gpu.onmessage=e=>reject(Error(e.data.error))
            gpu.postMessage({port:port1,shader,n},[port1])
            cpu.postMessage({port:port2,n},[port2])
        })
    } finally {
        clearTimeout(timer)
        workers.forEach(w=>w.terminate())
        urls.forEach(url=>URL.revokeObjectURL(url))
    }
}
