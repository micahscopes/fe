import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { createRequire } from 'node:module';
const { parse, write } = createRequire(import.meta.url)(process.argv[4]);

const corpus = process.argv[2] ?? '../webref-audit/corpus';
const ledger = process.argv[3] ?? 'corpus.tsv';
const files = readdirSync(corpus).filter(file => file.endsWith('.idl')).sort();
const kinds = new Map([
    ['interface', 1], ['interface mixin', 2], ['callback interface', 3],
    ['dictionary', 4], ['namespace', 5], ['enum', 6], ['typedef', 7],
    ['callback', 8], ['includes', 9],
]);
const raw = new Map();
const tree = new Map();
const primary = new Map();
for (const name of files) {
    const file = corpus + '/' + name;
    const bytes = readFileSync(file);
    raw.set(file, bytes);
    const definitions = parse(bytes.toString('utf8'), { sourceName: file });
    tree.set(file, definitions);
    for (const def of definitions) {
        if (!def.partial && def.type !== 'includes') {
            const name = def.tokens.name.value.replace(/^_/, '');
            assert(!primary.has(name), `duplicate reference name ${name}`);
            primary.set(name, file);
        }
    }
}

const records = readFileSync(ledger, 'utf8').trimEnd().split('\n');
let current = 0;
let definitions = 0;
let members = 0, fields = 0, requiredFields = 0;
let operations = 0, getters = 0, variadics = 0;
let links = 0;
let crossFilePartials = 0;
function consume(type, expected) {
    const record = records[current++]?.split('\t');
    assert.equal(record?.[0], type, `ledger row ${current}`);
    assert.deepEqual(record.slice(1, expected.length + 1), expected.map(String), `ledger row ${current}`);
    return record.slice(expected.length + 1);
}
function checkSpan(bytes, start, end, expected) {
    assert(end > start && end <= bytes.length, `invalid span ${start} to ${end}`);
    const actual = bytes.subarray(start, end).toString('utf8');
    // WebIDL2 preserves the trivia before the first token with the node.
    assert(expected.endsWith(actual), `unexpected spelling for ${actual.slice(0, 80)}`);
    const prefix = expected.slice(0, expected.length - actual.length);
    assert.equal(prefix.replace(/\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g, '').trim(), '');
}
for (const [file, ast] of tree) {
    const bytes = raw.get(file);
    let previousEnd = 0;
    for (const def of ast) {
        const name = (def.tokens.name?.value ?? def.tokens.target.value).replace(/^_/, '');
        const target = def.type === 'includes' ? def.tokens.mixin.value : (def.tokens.inheritance?.value ?? '');
        const [start, end, count] = consume('definition', [file, kinds.get(def.type), Boolean(def.partial), name, target]).map(Number);
        const resolvedMembers = def.members ?? [];
        assert.equal(count, resolvedMembers.length, `member count for ${name} in ${file}`);
        assert(start >= previousEnd, `overlapping declarations in ${file}`);
        checkSpan(bytes, start, end, write([def]));
        previousEnd = end;
        definitions++;
        let previousMemberEnd = start;
        for (const member of resolvedMembers) {
            const [begin, finish, ...metadata] = consume('member', [file, name]);
            const memberStart = Number(begin), memberEnd = Number(finish);
            if (def.type === 'dictionary') {
                assert.deepEqual(metadata, [member.name, String(member.required)], name+'.'+member.name);
                fields++;
                if (member.required) requiredFields++;
            } else if (['interface','interface mixin','callback interface','namespace'].includes(def.type)) {
                let expected = [0,'',0,0,false];
                if (member.type === 'operation' && !member.special && member.name) {
                    const args = member.arguments;
                    const variadic = args.some(a => a.variadic);
                    expected = [1,member.name,args.filter(a=>!a.optional&&!a.variadic).length,args.length,variadic];
                    operations++;
                    if (variadic) variadics++;
                } else if (member.type === 'attribute' && member.readonly && !member.special) {
                    expected = [2,member.name,0,0,false];
                    getters++;
                }
                assert.deepEqual(metadata, expected.map(String), file+' '+name+' '+write([member]));
            } else assert.deepEqual(metadata, []);
            assert(memberStart >= previousMemberEnd && memberEnd < end, `member outside ${name} in ${file}`);
            checkSpan(bytes, memberStart, memberEnd, write([member]));
            previousMemberEnd = memberEnd;
            members++;
        }
        const edges = def.partial ? [[1, name]] : def.type === 'includes'
            ? [[3, name], [4, target]] : target ? [[2, target]] : [];
        for (const [role, reference] of edges) {
            const origin = primary.get(reference);
            assert(origin, reference);
            assert.deepEqual(consume('link', [role, file, name, reference, origin]), []);
            links++;
            if (def.partial && origin !== file) crossFilePartials++;
        }
    }
}
assert.equal(current, records.length);
console.log(JSON.stringify({ files: files.length, definitions, members, fields, requiredFields, operations, getters, variadics, links, crossFilePartials }));
