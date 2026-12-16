// Diagnostic wrapper for the two trusted 4M Fe exports only. The Fe
// table, arithmetic, phase calculation and private passes are unchanged.
import assert from 'node:assert/strict'
import {readFileSync, writeFileSync, readdirSync, mkdirSync} from 'node:fs'
import {join, resolve} from 'node:path'
const [wasm, src, dst] = process.argv.slice(2)
assert.notEqual(resolve(src),resolve(dst))
const {instance:{exports:fe}} = await WebAssembly.instantiate(readFileSync(wasm),{env:{
  sys_wasm_log_u64(){throw Error('unexpected log')}, __fe_revert(){throw Error('Fe trap')},
}})
const masks = Array.from({length:7},(_,i)=>fe.exchange_partner(i))
assert.equal(masks[0],0)
assert.equal(masks[6],0)
// Independent insertion oracle for every port before emitting a shader.
let k = Array.from({length:64},(_,t)=>(t>>1)+32*(t%2))
for (const [d,m] of masks.entries()) {
  const next = []
  for(let t=0;t<64;t++){
    const p=t>>1, r=t%2, h=Number(!!(p&m))
    const dest = [0,1].map(j=>{
      const owner = d===0 ? 2*p+j : d===6 ? t : 2*(j===h?p:p^m)+r
      const port = d===0 ? r : d===6 ? j : h
      const b=2**d
      return 2*b*Math.floor(k[owner]/b)+k[owner]%b+port*b
    })
    assert.equal(dest[1],dest[0]+64)
    next.push(dest[0])
  }
  assert.equal(new Set(next).size,64)
  k=next
}
mkdirSync(dst,{recursive:true})
for(const file of readdirSync(src).filter(f=>f.endsWith('.wgsl'))){
  let code=readFileSync(join(src,file),'utf8')
  const match=/^placed-4-(0|9)\.wgsl$/.exec(file)
  if(match){
    const start=Number(match[1])
    assert(code.startsWith(`// fe-digit-v1 22 4 ${start} 256 8192 2064\n`))
    assert(code.includes('var<workgroup> scratch:'))
    code=`// fe-route-probe 22 ${start} 32 32768\n`+
      code.slice(code.indexOf('\n')+1,code.indexOf('var<workgroup> scratch:'))+`
@compute @workgroup_size(32)
fn main(@builtin(workgroup_id) group_id: vec3<u32>,
        @builtin(num_workgroups) count: vec3<u32>,
        @builtin(subgroup_invocation_id) p: u32,
        @builtin(subgroup_size) width: u32) {
  let pos = ${start}u;
  if width != 32u || !subgroupAll(p < 32u) || subgroupAdd(1u) != 32u ||
     any(count != vec3<u32>(32768u,1u,1u)) || arrayLength(&tile_in) < 4194304u ||
     arrayLength(&tile_out) < 4194304u || tile_header[0] != pos {
    atomicStore(&status.code,50u);
    return;
  }
  let g = group_id.x;
  let base = g + p * 32768u;
  var a = tile_in[base];
  var b = tile_in[base + 64u * 32768u];
  var c = tile_in[base + 32u * 32768u];
  var e = tile_in[base + 96u * 32768u];
  var x = p;
  var y = p+32u;
  var live = true;
  let masks = array<u32,7>(${masks.map(m=>m+'u').join(',')});
  for(var d=0u; d<7u; d++) {
    var lo: array<u32,4>;
    var hi: array<u32,4>;
    if live {
      lo = large_round(pos,g,d,x,a,b);
      if fault == 0u { hi = large_round(pos,g,d,y,c,e); }
      if any(vec4<u32>(lo[2],lo[3],hi[2],hi[3]) >= vec4<u32>(128u)) { fault = 50u; }
      if fault != 0u { atomicStore(&status.code,fault); }
    }
    let ok = subgroupAll(fault == 0u);
    live = live && ok;
    if d == 0u {
      a=lo[0]; b=hi[0]; c=lo[1]; e=hi[1];
      x=2u*p; y=x+1u;
    } else if d == 6u {
      a=lo[0]; b=lo[1]; c=hi[0]; e=hi[1];
    } else {
      let m=masks[d];
      let high=(p&m)!=0u;
      let u=subgroupShuffleXor(select(lo[1],lo[0],high),m);
      let v=subgroupShuffleXor(select(hi[1],hi[0],high),m);
      a=select(lo[0],u,high); b=select(u,lo[1],high);
      c=select(hi[0],v,high); e=select(v,hi[1],high);
      let bit=1u<<d;
      let low=bit-1u;
      x=(x&low)|((x&31u&~low)<<1u)|select(0u,bit,high);
      y=x+1u;
    }
  }
  if live {
    let mask=(1u<<pos)-1u;
    let dest=((g&~mask)<<7u)|(g&mask);
    tile_out[dest+(x<<pos)] = a;
    tile_out[dest+((x+64u)<<pos)] = b;
    tile_out[dest+(y<<pos)] = c;
    tile_out[dest+((y+64u)<<pos)] = e;
  }
}
`
  }
  writeFileSync(join(dst,file),code)
}
