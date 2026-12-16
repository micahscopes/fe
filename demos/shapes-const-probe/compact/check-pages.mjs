// Compare the Fe witness to the actual emitted fixed-placement shaders.
// Independently replay page lifetimes with simultaneous workgroup epochs.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'

const [wasm, dir] = process.argv.slice(2)
const trap=()=>{ throw Error('unexpected Fe trap') }
const {instance:{exports:fe}} = await WebAssembly.instantiate(readFileSync(wasm),
    {env:{receive_input(){throw Error('Unexpected input vector')},sys_wasm_log_u64:trap,__fe_revert:trap}})

function check(code, form, start) {
    const pages = form+1
    const bytes = fe.digit_shared_bytes(form)
    assert.equal(bytes, pages*4*129*4)
    assert.equal(code.split('\n')[0], `// fe-digit-v1 22 4 ${start} 256 8192 ${bytes}`)
    assert(code.includes(`var<workgroup> scratch: array<u32, ${512*pages}>;`))
    assert(code.includes(`var<workgroup> failed: array<atomic<u32>, ${4*pages}>;`))
    const rounds = code.split('let phase=').slice(1)
    assert.equal(rounds.length,7)
    let epoch=0
    const lastRead=new Map()
    for(const [r,body] of rounds.entries()) {
        assert(body.startsWith(r+'u;'))
        const page=fe.digit_page(form,r)
        assert(page < pages)
        assert((lastRead.get(page)??-1)<epoch, 'overlapping reuse')
        const prefix=page===0?'':'512u + '
        const flag=form===0?'tile_index':(4*page)+'u + tile_index'
        const pieces=body.split('workgroupBarrier();')
        assert.equal(pieces.length,2+fe.digit_reuse_barrier(form,r))
        const [write,read]=pieces
        const accesses=s=>Array.from(s.matchAll(/scratch\[(.*?)\](?=[ ;])/g),m=>m[1])
        const base=prefix+'128u * tile_index + '
        assert.deepEqual(accesses(write),[base+'2u * lane',base+'2u * lane + 1u'])
        assert.deepEqual(accesses(read),[base+'ports[2]',base+'ports[3]'])
        assert.equal(write.split('atomicStore(&failed['+flag+'],').length,3)
        assert(read.includes('live = '+(form?'live && ':'')+'atomicLoad(&failed['+flag+']) == 0u;'))
        lastRead.set(page,++epoch)
        epoch+=pieces.length-2
    }
    assert.equal(epoch,form?7:13)
}

for (const [form,name] of ['unrolled','alternating'].entries()) {
    for (const start of [0,9]) {
        const file=`${name}-4-${start}.wgsl`
        const code=readFileSync(join(dir,file),'utf8')
        check(code,form,start)
        const broken = code.replace('workgroupBarrier();','')
        assert.throws(()=>check(broken,form,start))
        if(form) {
            assert.throws(()=>check(code.replace('512u + 128u * tile_index','128u * tile_index'),form,start))
            assert.throws(()=>check(code.replace('failed[4u + tile_index]', 'failed[0u + tile_index]'),form,start))
        }
        console.log(file, 'checked')
    }
}
