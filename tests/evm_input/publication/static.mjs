import assert from "node:assert/strict"
import { execFileSync } from "node:child_process"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { call, deploy, localChain, send, word } from "../local.mjs"

const [reader, counter, ...extra] = process.argv.slice(2)
assert.ok(reader && counter && !extra.length, "usage: node static.mjs READER_OUTPUT COUNTER_OUTPUT")
const abi = JSON.parse(readFileSync(join(counter, "FunctionCounter.abi.json"), "utf8"))
const mix = abi.find(item => item.name === "mix")
const selector = sig => execFileSync("cast", ["sig", sig], { encoding: "utf8" }).trim().slice(2)

await localChain(async () => {
    const { to } = await deploy(counter, "FunctionCounter")
    const probe = await deploy(reader, "StaticReader")
    const inspect = selector("inspect(address)") + word(to)
    const checkStatic = async value => {
        const expected = "return 0x" + word(value) + word(0) + word(value)
        assert.equal(await call(probe.to, inspect), expected)
    }
    await checkStatic(10)
    const data = selector("mix(uint32,uint32,uint32)") + [2, 7, 1].map(word).join("")
    const receipt = await send({ to, data: "0x" + data })
    assert.equal(receipt.status, "0x1")
    await checkStatic(281)
    console.log("Static Get returned 10 then 281. Static Mix failed both times. Ordinary Mix wrote 281.")
    assert.equal(mix.stateMutability, "nonpayable", "Mix writes counter state")
})
