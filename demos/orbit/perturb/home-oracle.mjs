// Compare the opening view with interval iteration. Decode the entire
// camera expansion as a dyadic, rounding only at the old Q96 boundary.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
export const load=async (dir,name)=>{
    const packet=[]
    const {instance:{exports:api}}=await WebAssembly.instantiate(readFileSync(join(dir,name+'.wasm')),
        {env:{sys_wasm_log_u64:x=>packet.push(Number(x)),receive_input:()=>0,__fe_revert(){throw Error('revert')}}})
    return {api,packet}
}
const bits=1024n,unit=1n<<bits
function decode(word){
    const field=word>>>23&255
    assert.ok(field>0&&field<255)
    const magnitude=BigInt(0x800000|(word&0x7fffff))<<(bits+BigInt(field)-150n)
    return word>>>31?-magnitude:magnitude
}
const sum=xs=>xs.reduce((a,b)=>a+b,0n)
const product=([a,b],[c,d])=>{
    const products=[a*c,a*d,b*c,b*d]
    return [products.reduce((x,y)=>x<y?x:y)>>bits,(products.reduce((x,y)=>x>y?x:y)+unit-1n)>>bits]
}
export function escape(x,y,budget,detail){
    let r=[0n,0n],i=[0n,0n]
    for(let step=1;step<=budget;step++){
        const rr=product(r,r),ii=product(i,i),ri=product(r,i)
        r=[rr[0]-ii[1]+x,rr[1]-ii[0]+x]
        i=[2n*ri[0]+y,2n*ri[1]+y]
        const u=product(r,r),v=product(i,i)
        if(u[0]+v[0]>4n*unit){
            if(detail){
                const low=4n*unit*65536n/(u[1]+v[1])
                const high=4n*unit*65536n/(u[0]+v[0])
                assert.equal(low,high)
                detail.phase=Number(low)
            }
            return step
        }
        if(u[1]+v[1]>4n*unit)return null
    }
    return 0
}
export const round=x=>((x+(unit>>97n))>>(bits-96n))<<(bits-96n)
export function component(x){
    const n=(x<0n?-x:x)>>(bits-96n)
    const words=Array.from({length:4},(_,j)=>Number((n>>BigInt(j*32))&0xffffffffn))
    if(x<0n)words[3]+=0x80000000
    return words
}

export async function home(dir){
    const {api,packet}=await load(dir,'orbit_camera')
    api.orbit_explorer_home()
    const budget=api.orbit_explorer_steps(packet[8])
    const re=sum(packet.slice(0,4).map(decode)),im=sum(packet.slice(4,8).map(decode))
    return {budget,re,im,zoom:decode(packet[8]),zoomBits:packet[8]}
}
