#!/usr/bin/env bash
# From repo root, pass the public fixture's emitted keygen.wgsl.
# For signing pass signing.wgsl and the decoded public signature file.
# stdout is an async browser function. Read globalThis.slabPerf after calling it.
# Experimental JSPI probe for test_python_key0_0 only.
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -f "$tmp/key.wasm" "$tmp/opt.wasm"; rmdir "$tmp"' EXIT
python - "$@" <<'PY' | rustc -C link-arg=--allow-undefined --crate-type cdylib --target wasm32-unknown-unknown -C linker=wasm-ld --edition 2024 -O -Awarnings - -o "$tmp/key.wasm"
from pathlib import Path
import json,sys
plan=json.loads(Path(sys.argv[1]).with_suffix('.plan').read_text())
assert len(plan)==5 and all(type(item) is int and item>0 for item in plan)
print('const PLAN:[usize;5]=',plan,';')
p=Path('crates/gpu/tests/sphincs_permutation')
r=p.with_suffix('.rs').read_text()
print(r[r.index('type State ='):r.index('fn words(')])
if len(sys.argv)==3:
    expected=Path(sys.argv[2]).read_bytes()
    assert len(expected)==5646
    v=(p/'vector.rs').read_text().split('    if let Some(path)')[0]
    v=v.replace('let (r, index, digest) = fixture.randomizer','for _ in 0..28 { unsafe {super::tick(0);} let (r, index, digest) = fixture.randomizer')
    v=v.replace('assert_eq!(counters','unsafe{super::tick(1);} assert_eq!(counters')
    i=v.index('        for step in 0..CHAIN_STEPS')
    j=v.index('        let keys = leaves',i)
    v=v[:i]+"""if unsafe{super::mode()}==0 {
""" +v[i:j]+"""} else {
        let [tile,group,steps,rows,columns]=super::PLAN;
        assert_eq!((rows,columns,steps),(leaves.len(),CHAINS,CHAIN_STEPS));
        assert_eq!(positions[1].tree,positions[0].tree >> LOWER_HEIGHT);
        for (part,starts) in chains.chunks_mut(tile*columns).enumerate(){
            let count=starts.len();
            let mut frame=vec![0u8;36+20*count];
            frame[..4].copy_from_slice(&(count as u32).to_le_bytes());
            frame[4..8].copy_from_slice(&((part*tile) as u32).to_le_bytes());
            frame[12..30].copy_from_slice(&self.public_seed);
            frame[32..36].copy_from_slice(&(positions[0].tree as u32).to_le_bytes());
            for (slot,start) in frame[36..].chunks_exact_mut(20).zip(starts.iter()){
                slot[..N].copy_from_slice(start);
            }
            for offset in (0..steps).step_by(group) {
                frame[8..12].copy_from_slice(&(offset as u32).to_le_bytes());
                unsafe{super::dispatch(frame.as_mut_ptr(),count);}
            }
            for (slot,end) in frame[36..].chunks_exact(20).zip(starts){
                end.copy_from_slice(&slot[..N]);
            }
        }
    }
""" +v[j:]
    print('mod vector {',v,'assert_eq!(sig.as_slice(),&',list(expected),');}}}',sep=chr(10))
else:
    v=(p/'vector.rs').read_text().split('    let (r, index, digest)')[0]
    v=v.replace('    let mut key =','    for _ in 0..28 { unsafe{super::tick(0);} let mut key =')
    i=v.index('    let leaves = (0..1 << KEPT_HEIGHT)')
    j=v.index('    let kept =',i)
    v=v[:i]+'''let leaves = if unsafe{super::mode()}==0 {
    (0..1<<KEPT_HEIGHT).map(|leaf| fixture.wots_pk(Position{leaf,..top})).collect()
} else {
let mut leaves=Vec::new();
let width=1<<KEPT_HEIGHT;
let [tile,group_steps,steps,rows,columns]=super::PLAN;
assert_eq!((rows,columns,steps),(width as usize,CHAINS,CHAIN_STEPS));
for base in (0..width).step_by(tile) {
    let limit=width.min(base+tile);
    let count=(limit-base)*CHAINS;
    let mut frame=vec![0u8;32+20*count];
    frame[..4].copy_from_slice(&(count as u32).to_le_bytes());
    frame[4..8].copy_from_slice(&(base as u32).to_le_bytes());
    frame[12..30].copy_from_slice(public_seed);
    let starts=(base..limit).flat_map(|leaf|fixture.wots_starts(Position{leaf,..top}));
    for (slot,start) in frame[32..].chunks_exact_mut(20).zip(starts){
        slot[..N].copy_from_slice(&start);
    }
    for offset in (0..steps).step_by(group_steps) {
        frame[8..12].copy_from_slice(&(offset as u32).to_le_bytes());
        unsafe{super::dispatch(frame.as_mut_ptr(),count);}
    }
    for (i,group) in frame[32..].chunks_exact(20*CHAINS).enumerate(){
        let mut ends=[[0u8;N];CHAINS];
        for (s,e) in group.chunks_exact(20).zip(ends.iter_mut()){e.copy_from_slice(&s[..N]);}
        leaves.push(fixture.th(Position{leaf:base+i,..top}.address(WOTS_PK,0,0),ends.as_flattened()));
    }
} leaves};
'''+v[j:]
    print('mod vector {',v,'unsafe{super::tick(1);} assert_eq!(public_seed,&',list(bytes.fromhex('81bb540acd7d0f1cbe22541a629baac7dfab')),');assert_eq!(root,',list(bytes.fromhex('8050723f30790d0a7f2f3896bea66adaf442')),');}}}',sep=chr(10))
print('unsafe extern "C" {fn mode()->u32;fn tick(i:u32);fn dispatch(p:*mut u8,n:usize);} #[unsafe(no_mangle)] pub fn run(gpu:u32){vector::check(|s| *s=keccak_f1600(*s),|xs|for s in xs{*s=keccak_f1600(*s)});}')
PY
wasm-opt -all --disable-compact-imports --strip-debug -O3 "$tmp/key.wasm" -o "$tmp/opt.wasm"
python - "$1" "$tmp/opt.wasm" "$#" <<'PY'
import base64,json,sys
from pathlib import Path
source=Path(sys.argv[1]).read_text()
template=r'''async()=>{let dispatchFrame,row,rows=[],rec,now=()=>performance.now();async function init(code) {
  const adapter = await navigator.gpu?.requestAdapter({ powerPreference:"high-performance" });
  if (!adapter) throw new Error('No WebGPU fallback adapter');
  const { vendor, architecture, device: deviceName, description, isFallbackAdapter } = adapter.info;
  if (isFallbackAdapter) {
    throw new Error(`Expected hardware adapter, got ${vendor} ${architecture}`);
  }

  const device = await adapter.requestDevice({requiredFeatures:['timestamp-query']});
const querySet=device.createQuerySet({type:'timestamp',count:2}),resolve=device.createBuffer({size:16,usage:GPUBufferUsage.QUERY_RESOLVE|GPUBufferUsage.COPY_SRC});
  let deviceFailure;
  device.lost.then(info => { deviceFailure = `WebGPU device lost (${info.reason}) ${info.message}`; });
  device.addEventListener('uncapturederror', event => {
    deviceFailure = event.error.message;
  });

  async function checked(operation) {
    if (deviceFailure) throw new Error(deviceFailure);
    const filters = ['internal', 'out-of-memory', 'validation'];
    for (const filter of filters) device.pushErrorScope(filter);
    let result;
    let errors;
    try {
      result = await operation();
    } finally {
      errors = await Promise.all(filters.map(() => device.popErrorScope()));
    }
    const messages = errors.filter(Boolean).map(error => error.message);
    if (deviceFailure) messages.push(deviceFailure);
    if (messages.length) throw new Error(messages.join('\n'));
    return result;
  }

  const pipeline = await checked(async () => {
    const module = device.createShaderModule({ code });
    const { messages } = await module.getCompilationInfo();
    const errors = messages.filter(message => message.type === 'error');
    if (errors.length) {
      throw new Error(errors.map(error => `${error.lineNum}:${error.linePos} ${error.message}`).join('\n'));
    }
    return device.createComputePipelineAsync({
      layout: 'auto',
      compute: { module, entryPoint: 'main' },
    });
  });

  const cache=new Map();dispatchFrame = (encodedFrame, count,dest) => checked(async () => {
    const frame=encodedFrame;
    const outputSize = count * 20;
    const buffers = [];
    function buffer(size, usage) {
      let key=size+'-'+usage; if(!cache.has(key))cache.set(key,device.createBuffer({size,usage}));const result=cache.get(key);
      buffers.push(result);
      return result;
    }

    try {
      const input = buffer(frame.byteLength, GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST);
      const output = buffer(outputSize, GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC);
      const status = buffer(4, GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC | GPUBufferUsage.COPY_DST);
      const readback = buffer(outputSize + 24, GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST);
      row.push(now());device.queue.writeBuffer(input, 0, frame);
      device.queue.writeBuffer(status, 0, new Uint32Array(1));

      row.push(now());const encoder = device.createCommandEncoder();
      const pass = encoder.beginComputePass({timestampWrites:{querySet,beginningOfPassWriteIndex:0,endOfPassWriteIndex:1}});
      pass.setPipeline(pipeline);
      pass.setBindGroup(0, device.createBindGroup({
        layout: pipeline.getBindGroupLayout(0),
        entries: [
          { binding: 0, resource: { buffer: input } },
          { binding: 1, resource: { buffer: output } },
        ],
      }));
      pass.setBindGroup(1, device.createBindGroup({
        layout: pipeline.getBindGroupLayout(1),
        entries: [{ binding: 0, resource: { buffer: status } }],
      }));
      pass.dispatchWorkgroups(Math.ceil(count / 64));
      pass.end();
      encoder.copyBufferToBuffer(output, 0, readback, 0, outputSize);
      encoder.copyBufferToBuffer(status, 0, readback, outputSize, 4);
      encoder.resolveQuerySet(querySet,0,2,resolve,0);encoder.copyBufferToBuffer(resolve,0,readback,outputSize+8,16);device.queue.submit([encoder.finish()]);
      row.push(now());await readback.mapAsync(GPUMapMode.READ);

      row.push(now());const data = readback.getMappedRange();let q=new BigUint64Array(data,outputSize+8,2);row.push(Number(q[1]-q[0])/1e6);
      const code = new DataView(data).getUint32(outputSize, true);
      if (code !== 0) throw new Error(`Nonzero shader status ${code}`);
      dest.set(new Uint8Array(data,0,outputSize));
    } finally {
      buffers[3]?.unmap();
    }
  });

  return { vendor, architecture, device: deviceName, description, isFallbackAdapter };
}


let adapter=await init(SHADER_CODE);
let start;
let {instance}=await WebAssembly.instantiate(Uint8Array.fromBase64("WASM_DATA"),{env:{mode:()=>rec.gpu,tick(i){if(!i){rec={gpu:[0,1,1,0][rows.length%4],b:[]};start=now()}else if(i==1){rec.ms=now()-start;rows.push(rec)}else if(i==2){row=now()}else rec.b.push(now()-row)},dispatch:new WebAssembly.Suspending(async(p,k)=>{row=[k,now()];let f=new Uint8Array(instance.exports.memory.buffer,p,HEADER_BYTES+k*20);
await dispatchFrame(f,k,f.subarray(HEADER_BYTES));row.push(now());rec.b.push(row)})}})
let run=WebAssembly.promising(instance.exports.run);await run(1);globalThis.slabPerf=rows;return {adapter,n:rows.length,example:rows[1].b[0],times:rows.map(r=>r.ms)}}'''
print(template.replace('HEADER_BYTES','36' if sys.argv[3]=='2' else '32').replace('SHADER_CODE',json.dumps(source)).replace('WASM_DATA',base64.b64encode(Path(sys.argv[2]).read_bytes()).decode()))
PY
