// Fixed area, alternating order. Move the reference for each sub-band.
// Include a central zoom and a cheaper patch of the original view.
const orbit=await openOrbit(wasm,shaders[0])
try{
    const initial=[448,320,128,8,0,0,0xc0000000,0x80000000,0,0,0,0]
    const at=160*448+224
    const views=[initial,orbit.move(initial,at,at,1)]
    const samples=[]
    for(const [view,v] of views.entries()){
        const first=view?520:80
        const expected=new Uint32Array(1792*40),palette=expected.slice()
        for(let round=-1;round<5;round++){
            const sizes=[40,20,10,5]
            if(round>=0)sizes.push(...sizes.splice(0,round))
            for(const rows of sizes){
                let gpu=0,wall=0,maxGpu=0,maxWall=0,retries=0
                for(let y=0;y<40;y+=rows){
                    const start=performance.now()
                    const band=orbit.band(v,2,first+y,rows)
                    const result=await orbit.frame(band)
                    const elapsed=performance.now()-start
                    gpu+=result.gpu
                    wall+=elapsed
                    retries+=result.retries
                    maxGpu=Math.max(maxGpu,result.gpu)
                    maxWall=Math.max(maxWall,elapsed)
                    if(result.width!==1792||result.height!==rows)throw Error('band extent')
                    const offset=y*1792
                    if(round===-1&&rows===40){
                        expected.set(result.counts)
                        palette.set(result.colours)
                    }else if(result.counts.some((x,i)=>x!==expected[offset+i]||result.colours[i]!==palette[offset+i]))
                        throw Error('partition changed pixels')
                }
                if(round>=0)samples.push({view,first,round,rows,gpu,wall,maxGpu,maxWall,retries})
            }
        }
    }
    return {vendor:orbit.vendor,architecture:orbit.architecture,views,hashes,samples}
}finally{orbit.close()}
