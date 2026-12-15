// Use scalingInputs from ../check.js. Copy canonical input and output
// across the JS boundary. Keep library twiddle caches alive between runs.
async function measureCpu(encoded, n, repeats) {
    const bytes=Uint8Array.from(atob(encoded),x=>x.charCodeAt(0))
    const start=performance.now()
    const {instance}=await WebAssembly.instantiate(bytes)
    const {memory,words,transform}=instance.exports
    const ptr=words(n)
    const log={n,compileMs:performance.now()-start,samples:[]}
    const {inputs,wants}=scalingInputs(n)
    for(let round=0;round<=repeats;round++) {
        const index=Math.min(1,round)
        for(let j=0;j<2;j++) {
            const method=(round+j)%2
            const t=performance.now()
            new Uint32Array(memory.buffer,ptr,n).set(inputs[index])
            const begin=performance.now()
            transform(method)
            const end=performance.now()
            const got=new Uint32Array(memory.buffer,ptr,n).slice()
            const ms=performance.now()-t
            for(let i=0;i<n;i++) if(got[i]!==wants[index][i]) throw Error('mismatch '+method+' at '+i)
            log.samples.push({name:['Dit','Bowers'][method],round,index,ms,transformMs:end-begin})
        }
    }
    return log
}
