import {checkRecords} from './record-map.mjs'

const p = 2013265921n
function power(base, n) {
    let result = 1n
    while (n) {
        if (n & 1n) result = result*base%p
        n >>= 1n
        base = base*base%p
    }
    return result
}
const omega = power(31n, (p-1n)/16n)
if (power(omega,8n) !== p-1n) throw Error('Expected a primitive 16th root')
const matrix = Array.from({length:256}, (_,j) => power(omega, BigInt((j>>4)*(j&15))))
const count = 257
const input = new Uint32Array(count*16)
for (let i=0;i<16;i++) input[i*16+i] = 1
input.fill(0xffffffff, 17*16, 18*16)
input.fill(Number(p-1n), 18*16, 19*16)
let state = 123456789
for (let i=19*16;i<input.length;i++) {
    state = (Math.imul(state, 1664525)+1013904223) >>> 0
    input[i] = state
}

function verify(result) {
    if (result.length !== input.length) throw Error('Wrong spectrum length')
    for (let base=0;base<input.length;base+=16) {
        for (let k=0;k<16;k++) {
            let sum=0n
            for (let j=0;j<16;j++) sum += BigInt(input[base+j])*matrix[16*k+j]
            if (result[base+k] !== Number(sum%p)) throw Error('Mismatch at vector '+base/16+' bin '+k)
        }
    }
    return result.length
}

export async function checkWasm(bytes) {
    const {instance} = await WebAssembly.instantiate(bytes, {env:{__fe_revert(){throw Error('Fe fault')}}})
    const result = new Uint32Array(input.length)
    for (let base=0;base<input.length;base+=16) {
        const xs = input.subarray(base,base+16)
        for (let k=0;k<16;k++) result[base+k] = instance.exports.frequency(...xs,k)
    }
    return verify(result)
}

export function checkGpu(code, checked=false) {
    return checkRecords(code, input, count, 16, verify, checked ? new Uint32Array(count) : null)
}
