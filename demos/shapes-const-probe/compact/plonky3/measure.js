// Use the same inputs as ../check.js. Time through JS-readable output.
// Keep library twiddle caches alive between runs.
async function measureCpu(encoded, n, repeats, scaling=true) {
    const bytes=Uint8Array.from(atob(encoded),x=>x.charCodeAt(0))
    const start=performance.now()
    const {instance}=await WebAssembly.instantiate(bytes)
    const {memory,words,transform}=instance.exports
    const ptr=words(n)
    const log={n,compileMs:performance.now()-start,samples:[]}
    const vectors=scaling?scalingInputs(n):null
    const inputs=scaling?vectors.inputs:variedInputs(n)
    const wants=scaling?vectors.wants:inputs.map(reference)
    for(let round=0;round<=repeats;round++) {
        const index=scaling?Math.min(1,round):round%inputs.length
        for(let j=0;j<4;j++) {
            const method=(round+j)%4
            const t=performance.now()
            new Uint32Array(memory.buffer,ptr,n).set(inputs[index])
            const begin=performance.now()
            transform(method)
            const end=performance.now()
            const got=new Uint32Array(memory.buffer,ptr,n)
            const ms=performance.now()-t
            for(let i=0;i<n;i++) if(got[i]!==wants[index][i]) throw Error('mismatch '+method+' at '+i)
            log.samples.push({name:['Dit','Bowers','DitParallel','SmallBatch'][method],round,index,ms,transformMs:end-begin})
        }
    }
    return log
}

// Load after check.js. Supply the base64 Wasm bytes and the two WGSL strings.
async function compareBrowser(encoded, b65536, cached4, reverse=false) {
    const cpu=()=>measureCpu(encoded,65536,24,false)
    const gpu=()=>check({'cached4@measured':b65536},65536,24,false,true,null,{cached4})
    const order=reverse?[gpu,cpu,cpu,gpu]:[cpu,gpu,gpu,cpu]
    const logs=[]
    for(const run of order) logs.push(await run())
    return logs
}
