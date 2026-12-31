import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { balance, call, deploy, localChain, send, storageZero, word } from "../local.mjs"

const [directory, option, ...extra] = process.argv.slice(2)
const functions = option === "--functions"
assert.ok(directory && (!option || functions) && !extra.length,
    "usage: node actors.mjs OUTPUT_DIRECTORY [--functions]")
const read = (name, suffix) => readFileSync(join(directory, name + suffix), "utf8").trim()
const abi = name => JSON.parse(read(name, ".abi.json"))
const cast = (...args) => execFileSync("cast", args, { encoding: "utf8", timeout: 8000 }).trim().slice(2)
const forms = functions ? ["Declared", "Projected", "Function"] : ["Declared", "Projected"]

// Derive expectations independently of the compiler's JSON.
const constructor = { type: "constructor", inputs: [], stateMutability: "nonpayable" }
const fallback = { type: "fallback", stateMutability: "nonpayable" }
const uint32 = name => ({ name, type: "uint32" })
const method = (name, stateMutability, inputs, outputs = [uint32("")]) => ({
    type: "function", name, inputs, outputs, stateMutability,
})
const zero = method("zero", "view", [], [uint32(""), uint32("")])
const counter = [
    constructor,
    method("add", "payable", [uint32("delta")]),
    method("get", "payable", []),
    method("mix", "nonpayable", [uint32("a"), uint32("b"), uint32("c")]),
    method("forget", "view", [{ name: "ignored", type: "bool" }], []),
    zero,
    method("overflow", "nonpayable", [uint32("delta")]),
    fallback,
]

const selectors = {
    add: "cbe3a072",
    get: "6d4ce63c",
    mix: "df5f8908",
    forget: "23222c81",
    zero: "bc1b392d",
    overflow: "ef88932a",
    peek: "59e02dd7",
    secret: "d1efd30d",
}
const input = (name, ...args) => selectors[name] + args.map(word).join("")
const reply = value => "return 0x" + word(value)
const empty = "return 0x"
const zeroReply = reply(9) + word(100)
const revert = "revert 0x"
const arithmeticPanic = "revert 0x4e487b71" + word(0x11)
const noValue = "0x0"
const oneWei = "0x1"
const sevenWei = "0x7"

const scenarios = [
    ["add", [
        ["Get at deployment", input("get"), reply(10), 10, 97],
        ["Add 5", input("add", 5), reply(15), 15, 97],
        ["Add 7", input("add", 7), reply(22), 22, 97],
        ["Get after additions", input("get"), reply(22), 22, 97],
    ]],
    ["mix", [
        ["Mix 2, 7, 1", input("mix", 2, 7, 1), reply(281), 281, 97],
        ["Truncated Mix", input("mix", 2, 7, 1).slice(0, -2), revert, 281, 97],
    ]],
    ["dispatch", [
        ["Unknown selector", "deadbeef", empty, 10, 98],
        ["Truncated Add", input("add"), revert, 10, 98],
        ["Add with a wide word", input("add", 0x100000000n), revert, 10, 98],
        ["Forget false", input("forget", 0), empty, 10, 98],
        ["Forget true", input("forget", 1), empty, 10, 98],
        ["Forget invalid boolean", input("forget", 2), revert, 10, 98],
        ["Forget missing boolean", input("forget"), revert, 10, 98],
        ["Empty calldata", "", empty, 10, 99],
        ["Three-byte Zero prefix", selectors.zero.slice(0, 6), empty, 10, 100],
        ["Full Zero selector", input("zero"), zeroReply, 10, 100],
    ]],
    ["payment", [
        ["Paid Add", input("add", 3), reply(13), 13, 97, sevenWei, 7n],
        ["Paid Mix", input("mix", 2, 7, 1), revert, 13, 97, oneWei, 7n],
        ["Paid Forget", input("forget", 1), revert, 13, 97, oneWei, 7n],
        ["Paid Zero", input("zero"), revert, 13, 97, oneWei, 7n],
        ["Paid Overflow", input("overflow", 1), revert, 13, 97, oneWei, 7n],
        ["Paid fallback", "deadbeef", revert, 13, 97, oneWei, 7n],
        ["Paid prefix", selectors.zero.slice(0, 6), revert, 13, 97, oneWei, 7n],
        ["Paid empty", "", revert, 13, 97, oneWei, 7n],
        // Get retains read-only access even when it can accept a payment.
        ["Paid Get", input("get"), reply(13), 13, 97, oneWei, 8n],
    ]],
    ["overflow", [
        ["Write then overflow", input("overflow", 0xffffffffn), arithmeticPanic, 10, 97],
        ["Write then add without overflow", input("overflow", 1), reply(100), 100, 97],
    ]],
    ["publication", [
        ["Private helper uses fallback", input("secret"), empty, 10, 98],
        ["Unpublished read uses fallback", input("peek"), empty, 10, 99],
        ["Paid unpublished read", input("peek"), revert, 10, 99, oneWei],
    ]],
]

async function checkState(to, value, marker, funds, label) {
    const packed = (BigInt(marker) << 32n) | BigInt(value)
    assert.equal(await storageZero(to), packed, label + " packed value and marker in slot 0")
    assert.equal(await call(to, input("get")), reply(value), label + " Get")
    assert.equal(await balance(to), funds, label + " balance")
}

async function checkCounter(name) {
    assert.deepEqual(abi(name), counter, name + " ABI")
    const init = read(name, ".bin")
    assert.equal(await call(undefined, init, oneWei), revert, name + " paid construction")
    const failed = await send({ data: "0x" + init, value: oneWei })
    assert.equal(failed.status, "0x0")
    assert.deepEqual(failed.logs, [])

    let count = 1
    for (const [scenario, steps] of scenarios) {
        const { to } = await deploy(directory, name)
        const label = name + " " + scenario
        await checkState(to, 10, 97, 0n, label + " deployment")
        count++
        for (const [op, data, expected, value, marker, wei = noValue, funds = 0n] of steps) {
            const context = label + " " + op
            assert.equal(await call(to, data, wei), expected, context + " return data")
            const receipt = await send({ to, data: "0x" + data, value: wei })
            assert.equal(receipt.status, expected.startsWith("return ") ? "0x1" : "0x0", context)
            assert.deepEqual(receipt.logs, [], context + " logs")
            await checkState(to, value, marker, funds, context)
            count++
        }
    }
    assert.equal(count, 37)
    console.log(name, count, "checks passed")
}

// Only Get and Zero are published. A guest can use Get but cannot use Zero.
// The owner can use both but cannot call the unpublished Add.
async function checkReads(name) {
    assert.deepEqual(abi(name), [constructor, method("get", "view", []), zero])
    const { to } = await deploy(directory, name)
    const guest = await deploy(directory, "Guest")
    assert.equal(await call(guest.to, cast("sig", "inspect(address)") + word(to)), reply(10))
    assert.equal(await call(to, input("zero")), reply(9) + word(97))
    for (const [data, value] of [[input("add", 3), noValue], [input("get"), oneWei]]) {
        assert.equal(await call(to, data, value), revert)
        const receipt = await send({ to, data: "0x" + data, value })
        assert.equal(receipt.status, "0x0")
        await checkState(to, 10, 97, 0n, name)
    }
    console.log(name, "and Guest passed")
}

// The answer contains the same values as the inputs. A single byte string
// has one offset, while a tagged pair also holds a word for the tag.
const bytes = { name: "data", type: "bytes" }
const wire = [
    { name: "echo", signature: "echo(bytes)", inputs: [bytes] },
    { name: "tagged", signature: "tagged(bytes,uint32)", inputs: [bytes, uint32("tag")] },
]
const echoAbi = wire.map(({ name, inputs }) =>
    method(name, "pure", inputs, inputs.map(({ type }) => ({ name: "", type }))))

function byteCases() {
    const cases = []
    for (const { name, signature } of wire) {
        const selector = cast("sig", signature)
        const pair = name === "tagged"
        for (const n of [0, 1, 2, 31, 32, 33, 63, 64, 65, 96]) {
            const tag = 0x1837feb2 + n
            const data = Buffer.from(Array.from({ length: n }, (_, i) => (71 * i + n + 1) % 251 + 1))
            const head = pair ? word(64) + word(tag) : word(32)
            const payload = word(n) + data.toString("hex")
            const pad = (32 - n % 32) % 32
            const raw = head + payload
            const canonical = raw + "00".repeat(pad)
            const args = ["0x" + data.toString("hex")]
            if (pair) args.push(String(tag))
            assert.equal(canonical, cast("abi-encode", signature, ...args))
            const ok = "return 0x" + canonical
            const add = (label, body, expected, wei = noValue) =>
                cases.push([name + " " + n + " " + label, selector + body, expected, wei])
            add("canonical", canonical, ok)
            if (pad) {
                add("unpadded", raw, ok)
                add("dirty padding", raw + "ed".repeat(pad), ok)
            }
            add("truncated", raw.slice(0, -2), revert)
            if (n === 2) {
                add("paid", canonical, revert, oneWei)
                add("offset past end", word(512) + canonical.slice(64), revert)
                add("overstated length", head + word(256) + data.toString("hex"), revert)
                add("trailing bytes", canonical + "feff", ok)
                if (pair) add("wide tag", word(64) + word(1n << 32n) + payload, revert)
            }
        }
    }
    cases.push(["unknown selector", "fffffff0", revert], ["short selector", "123456", revert])
    assert.equal(cases.length, 75)
    return cases
}

async function checkBytes(name, cases) {
    assert.deepEqual(abi(name), echoAbi, name + " ABI")
    const { to } = await deploy(directory, name)
    for (const [label, data, expected, wei = noValue] of cases) {
        assert.equal(await call(to, data, wei), expected, name + " " + label)
        if (wei !== noValue) {
            const receipt = await send({ to, data: "0x" + data, value: wei })
            assert.equal(receipt.status, "0x0")
            assert.equal(await balance(to), 0n)
        }
    }
    console.log(name, cases.length, "checks passed")
}

const cases = byteCases()
await localChain(async () => {
    for (const form of forms) {
        await checkCounter(form + "Counter")
        await checkBytes(form + "Bytes", cases)
    }
    await checkReads("ReadOnly")
    if (functions) await checkReads("FunctionReadOnly")
})

if (functions) {
    const names = ["Guest", "ReadOnly", "FunctionReadOnly"]
    for (const form of forms) names.push(form + "Bytes", form + "Counter")
    for (const name of names) {
        const metadata = JSON.parse(read(name, ".metadata.json"))
        assert.deepEqual(metadata.output.abi, abi(name), name + " metadata")
    }
    console.log(names.length, "interfaces agree with their metadata")
}

// These equalities describe the pinned build. A compiler change can preserve
// behavior while producing different bytes.
for (const item of ["Counter", "Bytes"]) {
    for (const ext of [".bin", ".runtime.bin", ".abi.json"]) {
        const expected = read("Declared" + item, ext)
        assert.equal(read("Projected" + item, ext), expected, item + ext)
    }
    console.log("Declared" + item, "and Projected" + item, "match in creation code, runtime code and ABI")
}
