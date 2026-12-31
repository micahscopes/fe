import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { balance, call, localChain, send, word } from "../local.mjs"

const [directory, ...extra] = process.argv.slice(2)
assert.ok(directory && !extra.length, "usage: node installation.mjs OUTPUT_DIRECTORY")
const read = (name, suffix) => readFileSync(join(directory, name + suffix), "utf8").trim()
const cast = (...args) => execFileSync("cast", args, { encoding: "utf8", timeout: 8000 }).trim().slice(2)
const get = cast("sig", "get()")
const zero = cast("sig", "zero()")

// The ABI is checked as a result. It is never used to construct the input.
const reference = JSON.parse(read("DeclaredSeed", ".abi.json"))
assert.equal(reference.length, 3)
assert.equal(reference[0].type, "constructor")
assert.equal(reference[0].stateMutability, "payable")
assert.deepEqual(reference[0].inputs.map(i => [i.name, i.type]), [
    ["initial", "uint32"], ["marker", "uint32"],
])
assert.deepEqual(reference.slice(1).map(i => [i.name, i.stateMutability, i.outputs.map(o => o.type)]), [
    ["get", "view", ["uint32"]], ["zero", "view", ["uint32", "uint32"]],
])

const encode = (a, b) => word(a) + word(b)
assert.equal(cast("abi-encode", "f(uint32,uint32)", "2", "7"), encode(2, 7))
const values = [[2, 7], [7, 2], [0, 0], [0xffffffff, 0], [1, 0xffffffff]]
const malformed = [
    "", word(2),
    // Code reads past the end are zero padded. A missing zero must still fail.
    encode(2, 0).slice(0, -2),
    encode(2 ** 32, 7), encode(2, 2 ** 32),
]

async function observe(receipt, a, b, value) {
    assert.equal(receipt.status, "0x1")
    const to = receipt.contractAddress
    assert.equal(await balance(to), BigInt(value))
    assert.equal(await call(to, get), "return 0x" + word(a))
    assert.equal(await call(to, zero), "return 0x" + word(9) + word(b))
    // Payment at deployment cannot make a read method payable.
    assert.equal(await call(to, get, "0x1"), "revert 0x")
    assert.equal(await call(to, ""), "revert 0x")
    assert.equal(await call(to, "ffffffff"), "revert 0x")
    assert.equal(await call(to, get), "return 0x" + word(a))
}

await localChain(async () => {
    for (const name of ["DeclaredSeed", "PaidSeed", "FreeSeed"]) {
        const abi = JSON.parse(read(name, ".abi.json"))
        assert.deepEqual(JSON.parse(read(name, ".metadata.json")).output.abi, abi)
        const expected = structuredClone(reference)
        const payable = name !== "FreeSeed"
        if (!payable) expected[0].stateMutability = "nonpayable"
        assert.deepEqual(abi, expected)

        const image = read(name, ".bin")
        const create = (hex, value = "0x0") => send({ data: "0x" + image + hex, value })
        for (const [a, b] of values) await observe(await create(encode(a, b)), a, b, 0)
        const paid = await create(encode(2, 7), "0x3")
        if (payable) await observe(paid, 2, 7, 3)
        else assert.equal(paid.status, "0x0")
        for (const input of malformed) {
            assert.equal((await create(input)).status, "0x0", name + " accepted 0x" + input)
        }
        const bytes = read(name, ".runtime.bin").length / 2
        console.log(name, "passed installation checks,", image.length / 2, "creation bytes,", bytes, "runtime bytes")
    }
})
