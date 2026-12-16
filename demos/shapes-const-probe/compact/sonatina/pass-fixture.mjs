// One graph interpretation for WebGPU and native Vulkan.
export async function passFixture({command,schedule,graph,pair},reference,variedInputs) {
    const n=65536, bytes=n*4, p=2013265921n, R=1n<<32n
    const scaled=x=>Number(BigInt(x)*R%p)
    const trap=()=>{throw Error('Unexpected Fe host call')}
    const load=async b64=>(await WebAssembly.instantiate(
        Uint8Array.from(atob(b64),x=>x.charCodeAt(0)),
        {env:{__fe_revert:trap,receive_input:trap,sys_wasm_log_u64:trap}})).instance.exports
    const {graph_word}=await load(graph)
    const {weighted_component}=await load(pair)
    const powers=new Uint32Array(n)
    let w=1n
    for(let i=0;i<n;i++,w=w*1421947380n%p) powers[i]=scaled(w)
    const params=new Uint32Array(n*16)
    const destinations=new Uint32Array(n*16)
    for(let d=0;d<16;d++) for(let i=0;i<n/2;i++) {
        for(let side=0;side<2;side++) {
            const at=d*n+i+side*(n/2)
            const exponent=graph_word(command,schedule,d,i,4+side)>>>0
            const slot=graph_word(command,schedule,d,i,2+side)>>>0
            if(exponent>=n || slot>=n) throw Error('Invalid graph entry')
            params[at]=powers[exponent]
            destinations[at]=slot
        }
    }
    function expected(input) {
        const cuts=new Uint32Array(n*16)
        for(let d=0;d<16;d++) {
            const prev=d?cuts.subarray((d-1)*n,d*n):input
            for(let i=0;i<n/2;i++) {
                const a=d*n+i,b=a+n/2
                for(let side=0;side<2;side++)
                    cuts[d*n+destinations[side?b:a]]=weighted_component(
                        prev[i],prev[i+n/2],params[a],params[b],side)
            }
        }
        return cuts
    }
    function* vectors() {
        for(const xs of variedInputs(n)) {
            const input=Uint32Array.from(xs,scaled)
            const cuts=expected(input)
            const want=Uint32Array.from(reference(xs),scaled)
            for(let i=0;i<n;i++) if(want[i]!==cuts[15*n+i]) throw Error('Wasm vs BigInt at '+i)
            yield {input,cuts}
        }
    }
    return {n,bytes,params,vectors}
}
