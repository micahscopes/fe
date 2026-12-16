import {checkRecords} from './record-map.mjs'

// Repeat every pair with successful and faulting lanes in the same
// workgroup. The extra invocation exercises an incomplete final group.
const edge = [0,1,2,3,4,0x80000000,0xfffffffe,0xffffffff]
function fixture(entry) {
    const pair = entry === 'checked_pair'
    if (!pair && !['index_first','add_first'].includes(entry)) throw Error('Unknown entry')
    const width = pair ? 2 : 1
    const count = 257
    const input = new Uint32Array(count*width)
    const codes = new Uint32Array(count)
    const expected = new Uint32Array(count*width)
    for (let i=0; i<count; i++) {
        const a = edge[i%8], b = pair ? edge[(i>>3)%8] : a
        input[i*width] = a
        if (pair) input[i*width+1] = b
        if (a===0xffffffff && entry!=='index_first') codes[i] = 0x11
        else if (b>=4) codes[i] = 0x32
        else {
            const word = [11,13,17,19][b]
            expected[i*width] = pair ? a+1 : (a+1)^word
            if (pair) expected[i*width+1] = word
        }
    }
    return {width,count,input,codes,expected}
}

export async function checkWasm(bytes, entry) {
    const {width,count,input,codes,expected} = fixture(entry)
    const trap = Symbol('panic')
    let payload
    const {instance} = await WebAssembly.instantiate(bytes,{env:{
        __fe_revert(offset,size) {
            payload = new Uint8Array(instance.exports.memory.buffer,offset,size).slice()
            throw trap
        }
    }})
    for (let i=0; i<count; i++) {
        for (let j=0; j<width; j++) {
            payload = undefined
            try {
                const word = width===2 ? instance.exports.component(input[2*i],input[2*i+1],j)
                    : instance.exports[entry](input[i])
                if (codes[i] || (word>>>0)!==expected[width*i+j]) throw Error('Wrong value at '+i)
            } catch (error) {
                if (error!==trap) throw error
                const want = new Uint8Array(36)
                want.set([78,72,123,113])
                want[35] = codes[i]
                if (!codes[i] || payload.length!==36 || payload.some((x,k)=>x!==want[k]))
                    throw Error('Wrong panic at '+i)
            }
        }
    }
    return {entry,count,faults:codes.filter(Boolean).length}
}

export function checkGpu(code, entry) {
    const {width,count,input,codes,expected} = fixture(entry)
    return checkRecords(code,input,count,width,words=>{
        for (let i=0; i<words.length; i++)
            if (!codes[Math.floor(i/width)] && words[i]!==expected[i])
                throw Error('Wrong successful output word '+i)
        return count
    }, codes)
}
