import {readFileSync,writeFileSync} from 'node:fs'
import {join} from 'node:path'

export function replay(dir,entry,input,oracle,emitGpu=true,params=null){
    // Native replay consumes the identical oracle, including failed lanes.
    const rows=Buffer.alloc(12*input.length)
    for(const [i,x] of input.entries()){
        rows.writeUInt32LE(x,12*i)
        rows.writeUInt32LE(oracle[i][0],12*i+4)
        rows.writeUInt32LE(oracle[i][1],12*i+8)
    }
    writeFileSync(join(dir,entry+'.cases'),rows)
    if(params){
        const words=Buffer.alloc(4*params.length)
        params.forEach((x,i)=>words.writeUInt32LE(x,4*i))
        writeFileSync(join(dir,entry+'.params'),words)
    }
    const local=path=>readFileSync(new URL('../../../shapes-const-probe/compact/'+path,import.meta.url),'utf8')
    if(!emitGpu)return
    const code=readFileSync(join(dir,entry+'.wgsl'),'utf8')
    return `async()=>{
    ${local('gpu-host.js')}
    ${local('sonatina/record-map.mjs').replace('export ','')}
    const input=Uint32Array.from(${JSON.stringify([...input])}),expected=${JSON.stringify(oracle)}
    return checkRecords(${JSON.stringify(code)},input,input.length,1,words=>{
        for(let i=0;i<input.length;i++)if(!expected[i][0]&&words[i]!==expected[i][1])throw Error('Bad value '+i)
        return input.length
    },Uint32Array.from(expected,x=>x[0]),${params?"Uint32Array.from("+JSON.stringify(params)+")":"null"})
    }`
}
