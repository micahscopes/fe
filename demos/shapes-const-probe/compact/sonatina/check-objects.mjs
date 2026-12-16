import {checkRecords} from './record-map.mjs'

const entries = ['borrowed_pair','loop_pair','unrolled_pair']
const count = 1025
const input = new Uint32Array(9*count)
let seed = 12345
for (let i=0; i<count; i++) {
    for (let j=0; j<8; j++) {
        seed = (Math.imul(seed,1664525)+1013904223)>>>0
        input[9*i+j] = seed
    }
    input[9*i+8] = i===count-1 ? 0xffffffff : i
}

function verify(entry,result) {
    if (!entries.includes(entry) || result.length!==2*count) throw Error('Invalid object map')
    for (let i=0; i<count; i++) {
        const offset = input[i*9+8]
        const rounds = entry==='borrowed_pair' ? 1 : entry==='loop_pair' ? (offset>>>3)&15 : 4
        for (let port=0; port<2; port++) {
            let value = 0
            for (let j=0; j<rounds; j++) {
                const index = (offset^j^(port*4))&7
                value = ((value<<1)^input[i*9+index])>>>0
            }
            if (result[i*2+port]!==value) throw Error(entry+' mismatch at '+i+','+port)
        }
    }
    return count
}

export async function checkWasm(bytes) {
    const {instance} = await WebAssembly.instantiate(bytes,{env:{__fe_revert(){throw Error('Fe fault')}}})
    const result = new Uint32Array(2*count)
    return entries.map((entry,mode)=>{
        for(let i=0; i<count; i++) {
            const row = input.subarray(i*9,i*9+9)
            for(let port=0; port<2; port++) result[i*2+port] = instance.exports.component(...row,mode,port)
        }
        return [entry,verify(entry,result)]
    })
}

export function checkGpu(code,entry) {
    return checkRecords(code,input,count,2,words=>verify(entry,words))
}
