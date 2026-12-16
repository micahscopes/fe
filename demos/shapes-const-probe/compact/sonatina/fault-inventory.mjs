// Diagnostic for this Fe portable IR format. Refuse unfamiliar payload
// constructions. This script never transforms IR or authorizes lowering.
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
const text = readFileSync(process.argv[2], 'utf8')
const constants = new Map()
for (const [,name,raw] of text.matchAll(/^global private const \[i8; 36\] (\$\w+) = (\[.*\]);$/gm)) {
    const bytes = JSON.parse(raw)
    if (bytes.length === 36 && bytes.slice(0,4).join() === '78,72,123,113'
        && bytes.slice(4,35).every(n=>n===0)) constants.set(name,bytes[35])
}
const funcs = new Map()
for (const [,name,body] of text.matchAll(/^func [^%\n]*%(\w+)\(.*?\{\n([\s\S]*?)^\}/gm))
    funcs.set(name,body)
const seen = new Set()
const counts = new Map()
function visit(name) {
    if (seen.has(name)) return
    seen.add(name)
    const body = funcs.get(name)
    assert.ok(body, 'Missing function '+name)
    const sites = [...body.matchAll(/(v\d+)\.i32 = sym_addr (\$\w+);\s+(v\d+)\.\*i8 = int_to_ptr \1 \*i8;\s+call %host_revert \3 36\.i32;\s+unreachable;/g)]
    assert.equal(sites.length, [...body.matchAll(/call %host_revert\b/g)].length, name)
    for (const [, ,key] of sites) {
        const code = constants.get(key)
        assert.ok(Number.isInteger(code), key)
        counts.set(code,(counts.get(code)??0)+1)
    }
    for (const [,callee] of body.matchAll(/call %(\w+)\b/g))
        if (callee !== 'host_revert') visit(callee)
}
visit(process.argv[3])
console.log(process.argv[3],Object.fromEntries(counts))
