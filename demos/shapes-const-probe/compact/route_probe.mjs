// Diagnostic wrapper for the two trusted 4M Fe exports only. The Fe
// table, arithmetic, phase calculation and private passes are unchanged.
import assert from 'node:assert/strict'
import {readFileSync, writeFileSync, readdirSync, mkdirSync} from 'node:fs'
import {join, resolve} from 'node:path'
const [wasm, src, dst] = process.argv.slice(2)
assert.notEqual(resolve(src),resolve(dst))
const {instance:{exports:fe}} = await WebAssembly.instantiate(readFileSync(wasm),{env:{receive_input(){throw Error('Unexpected input vector')},
  sys_wasm_log_u64(){throw Error('unexpected log')}, __fe_revert(){throw Error('Fe trap')},
}})
const specialized=process.argv[6]==='basis'
const columns=specialized && Array.from({length:8},(_,d)=>
  Array.from({length:6},(_,i)=>fe.exchange_owner_column(d,i)))
// Each output bit has exactly one source in these layouts. Combine
// input bits with equal displacement into one masked shift.
function ownerExpr(row,local){
  assert.deepEqual([...row].sort((a,b)=>a-b),[1,2,4,8,16,32])
  const groups=new Map()
  for(let i=0;i<5;i++){
    const shift=Math.log2(row[i+1])-i
    groups.set(shift,(groups.get(shift)??0)|(1<<i))
  }
  const terms=Array.from(groups,([shift,mask])=>{
    const x=mask===31?'p':`(p & ${mask}u)`
    return shift===0?x:`(${x} ${shift>0?'<<':'>>'} ${Math.abs(shift)}u)`
  })
  if(local)terms.push(row[0]+'u')
  return terms.join(' | ')
}
function checkOwners(row,expected){
  for(let t=0;t<64;t++){
    const actual=row.reduce((v,c,i)=>v^((t>>i&1)*c),0)
    assert.equal(actual,expected[t],`wrong logical butterfly at physical pair ${t}`)
  }
}
const masks = Array.from({length:7},(_,i)=>fe.exchange_partner(i))
assert.equal(masks[0],0)
assert.equal(masks[6],0)
// Independent insertion oracle for every port before emitting a shader.
let k = Array.from({length:64},(_,t)=>(t>>1)+32*(t%2))
if(specialized)checkOwners(columns[0],k)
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
  if(specialized)checkOwners(columns[d+1],next)
  k=next
}
if(specialized){
  const swapped=columns[7].slice()
  ;[swapped[1],swapped[2]]=[swapped[2],swapped[1]]
  assert.throws(()=>checkOwners(swapped,k),/wrong logical butterfly/)
}
const mode=process.argv[5] ?? 'direct1'
assert(mode==='shared' || /^(direct[148]|stripe[48])$/.test(mode))
if(specialized)assert.notEqual(mode,'shared')
const tiles=mode==='shared'?4:Number(mode.at(-1))
const striped=mode.startsWith('stripe')
const groups=32768/tiles, threads=32*tiles, scratch=striped?threads*16:0
let preload=''
if(striped){
  const columns=Array.from({length:Math.log2(threads)},(_,i)=>fe.stripe_column(tiles,i))
  const word=i=>columns.reduce((v,col,j)=>v^((i>>j&1)*col),0)
  for(let i=0;i<threads;i++) assert.equal(word(i),i%tiles+Math.floor(i/tiles)*32768)
  const offset=columns.map((col,j)=>`((loader >> ${j}u & 1u)*${col}u)`).join(' ^ ')
  preload=`
  let loader = sg * 32u + p;
  let addr = group_id.x * ${tiles}u + (${offset});
  let write_slot = loader ^ (loader >> 5u);
  let logical = p * ${tiles}u + sg;
  let read_slot = logical ^ (logical >> 5u);
`
  for(let i=0;i<4;i++)
    preload+=`  stage[write_slot + ${i*threads}u] = tile_in[addr + ${i*32*32768}u];\n`
  preload+='  workgroupBarrier();\n'
  for(const [i,v] of ['a','c','b','e'].entries())
    preload+=`  var ${v} = stage[read_slot + ${i*threads}u];\n`
}
mkdirSync(dst,{recursive:true})
for(const file of readdirSync(src).filter(f=>f.endsWith('.wgsl'))){
  let code=readFileSync(join(src,file),'utf8')
  const match=/^placed-4-(0|9)\.wgsl$/.exec(file)
  if(match && mode==='shared'){
    assert.equal(process.argv[6],'unroll')
    const loop=code.indexOf('  for (var phase = 0u; phase < 7u; phase++) {')
    const body=code.indexOf('    var ports:',loop)
    const end=code.indexOf('\n  }\n  if live {',body)
    assert(loop>0 && body>loop && end>body)
    const rounds=masks.map((_,d)=>`  {
    let phase=${d}u;
${code.slice(body,end)}
  }`)
    code=code.slice(0,loop)+rounds.join('\n')+code.slice(end+4)
  } else if(match){
    const start=Number(match[1])
    assert(code.startsWith(`// fe-digit-v1 22 4 ${start} 256 8192 2064\n`))
    assert(code.includes('var<workgroup> scratch:'))
    code=`// fe-route-probe 22 ${start} ${threads} ${groups}${tiles===1?"":" "+scratch}\n`+
      code.slice(code.indexOf('\n')+1,code.indexOf('var<workgroup> scratch:'))+`
${striped?`var<workgroup> stage: array<u32, ${threads*4}>;`:""}
@compute @workgroup_size(${threads})
fn main(@builtin(workgroup_id) group_id: vec3<u32>,
        @builtin(num_workgroups) count: vec3<u32>,
        ${tiles===1?"":"@builtin(subgroup_id) sg: u32,"}
        @builtin(subgroup_invocation_id) p: u32,
        @builtin(num_subgroups) subgroups: u32,
        @builtin(subgroup_size) width: u32) {
  let pos = ${start}u;
  if subgroups != ${tiles}u || width != 32u || any(count != vec3<u32>(${groups}u,1u,1u)) || arrayLength(&tile_in) < 4194304u ||
     arrayLength(&tile_out) < 4194304u || tile_header[0] != pos {
    atomicStore(&status.code,50u);
    return;
  }
  ${tiles===1?"let sg = 0u;":""}
  let g = group_id.x * ${tiles}u + sg;
  ${striped?preload:`let base = g + p * 32768u;
  var a = tile_in[base];
  var b = tile_in[base + 64u * 32768u];
  var c = tile_in[base + 32u * 32768u];
  var e = tile_in[base + 96u * 32768u];
  `}
  if !subgroupAll(p < 32u) || subgroupAdd(1u) != 32u {
    atomicStore(&status.code,50u);
    return;
  }
  ${specialized?'':'var x = p;\n  var y = p+32u;'}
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
      ${specialized?'':'x=2u*p; y=x+1u;'}
    } else if d == 6u {
      a=lo[0]; b=lo[1]; c=hi[0]; e=hi[1];
    } else {
      let m=masks[d];
      let high=(p&m)!=0u;
      let u=subgroupShuffleXor(select(lo[1],lo[0],high),m);
      let v=subgroupShuffleXor(select(hi[1],hi[0],high),m);
      a=select(lo[0],u,high); b=select(u,lo[1],high);
      c=select(hi[0],v,high); e=select(v,hi[1],high);
      ${specialized?'':`let bit=1u<<d;
      let low=bit-1u;
      x=(x&low)|((x&31u&~low)<<1u)|select(0u,bit,high);
      y=x+1u;`}
    }
  }
  if live {
    ${specialized?`let x=${ownerExpr(columns[7],0)}; let y=${ownerExpr(columns[7],1)};`:''}
    let mask=(1u<<pos)-1u;
    let dest=((g&~mask)<<7u)|(g&mask);
    tile_out[dest+(x<<pos)] = a;
    tile_out[dest+((x+64u)<<pos)] = b;
    tile_out[dest+(y<<pos)] = c;
    tile_out[dest+((y+64u)<<pos)] = e;
  }
}
`
    if(specialized || process.argv[6]==='unroll'){
      // Hold the helpers and memory operations fixed, specialize only
      // the loop index. The validated masks are now compile-time literals.
      const loop=code.indexOf('  for(var d=0u; d<7u; d++) {')
      const body=code.indexOf('    var lo:',loop)
      const end=code.indexOf('\n  }\n  if live {',body)
      assert(loop>0 && body>loop && end>body)
      const rounds=masks.map((m,d)=>`  {
    let d=${d}u;
    ${specialized?`let x=${ownerExpr(columns[d],0)}; let y=${ownerExpr(columns[d],1)};`:''}
${code.slice(body,end).replace("masks[d]",m+"u")}
  }`)
      code=code.slice(0,loop)+rounds.join('\n')+code.slice(end+4)
    }
  }
  writeFileSync(join(dst,file),code)
}
