// Emitted beside the generated WebIDL host. Bind the Fe reply to the
// reader that owns the promise, independently of settlement order.
export function bindReadback(resolve){
    const pending=new WeakMap()
    return async function readback(read,ticket,mode,offset,length,submit,finish){
        if(pending.has(read))throw Error('Readback already pending')
        pending.set(read,ticket)
        let mapped=false,answered=false
        function reply(...args){
            if(answered||!pending.has(read))throw Error('Expired reply')
            answered=true
            return resolve(pending.get(read),ticket,...args)>>>0
        }
        try{
            try{
                const submission=submit()
                if(submission!==undefined)await submission
                await host.GPUBuffer_mapAsync(read,mode,offset,length)
            }catch(error){
                finish(reply,null)
                throw error
            }
            mapped=true
            // The range is a synchronous loan. The consumer copies anything
            // it needs before returning. The browser detaches it at unmap.
            const result=finish(reply,()=>{
                if(!mapped)throw Error('Expired mapping')
                return host.GPUBuffer_getMappedRange(read,offset,length)
            })
            if(!answered||typeof result?.then==='function')throw Error('Incomplete map reply')
            return result
        }finally{
            answered=true
            pending.delete(read)
            if(mapped){
                mapped=false
                host.GPUBuffer_unmap(read)
            }
        }
    }
}
