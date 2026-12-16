import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'

const fault = Symbol('Fe revert')
let payload
const {instance} = await WebAssembly.instantiate(readFileSync(process.argv[2]), {
    env: {__fe_revert(offset, size) {
        payload = new Uint8Array(instance.exports.memory.buffer, offset, size).slice()
        throw fault
    }}
})
for (const entry of ['add_first', 'index_first']) {
    const run = instance.exports[entry]
    for (const [index, word] of [11, 13, 17, 19].entries())
        assert.equal(run(index), word ^ (index+1))
    for (const index of [4, 0x80000000, 0xfffffffe, 0xffffffff]) {
        payload = undefined
        assert.throws(() => run(index), e => e === fault)
        const code = entry === 'add_first' && index === 0xffffffff ? 0x11 : 0x32
        const expected = new Uint8Array(36)
        expected.set([0x4e, 0x48, 0x7b, 0x71])
        expected[35] = code
        assert.deepEqual(payload, expected)
    }
}
console.log('8 values and 8 ordered fault payloads matched')
