// Independent ABI and routing check against the overview and deep-grid shaders.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
const read=name=>readFileSync(join(process.argv[2],name))
let words=[]
const {instance:{exports:fe}}=await WebAssembly.instantiate(read('perturb_reference.wasm'),{env:{
    sys_wasm_log_u64:x=>words.push(Number(x)),receive_input(){throw Error('unexpected input')},
    __fe_revert(){throw Error('unexpected trap')},
}})
const shaders=['pixels','horizontal','vertical','fade'].map(name=>read('orbit_'+name+'.wgsl').toString())
const plans=[[[0,[0,1]]],[[1,[0,1,2,3]],[2,[0,1,3,4]]],[[3,[0,1,2,3,4,5,6]]]]
plans.push([[0,[0,1,2]]],[[0,[0,1,2,3]]])
let checked=0
for(const [op,passes] of plans.entries()){
    for(const n of [1,63,64,65,224*160,1792*1280,65534*64]){
        words=[]
        assert.equal(fe.orbit_dispatch(op,n),passes.length)
        for(const [id,slots] of passes){
            const shader=op===4?read('explorer_slice.wgsl').toString():op===3?read('explorer_pixels.wgsl').toString():shaders[id]
            const width=Number(shader.match(/@workgroup_size\((\d+)\)/)[1])
            const data=[...shader.matchAll(/@group\(0\) @binding\((\d+)\) var<storage, (\w+)>/g)]
            assert.deepEqual(data.map(m=>[Number(m[1]),m[2]]),
                slots.map((_,i)=>[i,i===slots.length-1?'read_write':'read']))
            assert.match(shader,/@group\(1\) @binding\(0\) var<storage, read_write> status/)
            const expected=[slots.length,...slots,1,id,2,0,0,2,1,1,3,Math.ceil(n/width)+1,4]
            assert.deepEqual(words.splice(0,expected.length),expected)
            checked++
        }
        assert.deepEqual(words,[])
    }
}
for(const [op,n] of [[0,0],[1,65534*64+1],[2,0xffffffff],[5,64],[0xffffffff,1]]){
    assert.equal(fe.orbit_dispatch(op,n),0)
    assert.deepEqual(words,[])
}
console.log(checked,'passes across six shader interfaces, 5 empty refusals')
