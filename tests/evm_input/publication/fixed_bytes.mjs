import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { call, deploy, localChain, send } from "../local.mjs"

const [directory, ...extra] = process.argv.slice(2)
assert.ok(directory && !extra.length, "usage: node fixed_bytes.mjs OUTPUT_DIRECTORY")
const read = suffix => JSON.parse(readFileSync(join(directory, "FixedEcho." + suffix + ".json"), "utf8"))
const abi = read("abi")
assert.deepEqual(read("metadata").output.abi, abi)
assert.equal(abi.length, 1)
const [method] = abi
assert.equal(method.type, "function")
assert.equal(method.name, "echo")
assert.equal(method.stateMutability, "pure")
assert.deepEqual(method.inputs.map(i => i.name), ["left", "right"])
for (const fields of [method.inputs, method.outputs]) {
    assert.deepEqual(fields.map(i => i.type), ["bytes1", "bytes32"])
}

const cast = (...args) => execFileSync("cast", args, { encoding: "utf8", timeout: 8000 }).trim().slice(2)
const signature = "echo(bytes1,bytes32)"
const selector = cast("sig", signature)
const right = Array.from({ length: 32 }, (_, i) => (i + 16).toString(16)).join("")
const payload = "ab" + "00".repeat(31) + right
assert.equal(cast("abi-encode", signature, "0xab", "0x" + right), payload)
assert.notEqual(selector, "ffffffff")

await localChain(async () => {
    const { to, bytes } = await deploy(directory, "FixedEcho")
    const valid = selector + payload
    assert.equal(await call(to, valid), "return 0x" + payload)
    const invalid = ["", selector.slice(0, 6), selector, "ffffffff" + payload, valid.slice(0, -2)]
    for (const data of invalid) assert.equal(await call(to, data), "revert 0x")
    assert.equal(await call(to, valid, "0x1"), "revert 0x")
    assert.equal((await send({ to, data: "0x" + valid, value: "0x1" })).status, "0x0")
    assert.equal(await call(to, valid), "return 0x" + payload)
    console.log("FixedEcho returned both fields in order and rejected malformed calls and payment,", bytes, "runtime bytes")
})
