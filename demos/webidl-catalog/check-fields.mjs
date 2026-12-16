// Run in the output directory beside the native catalog.
import assert from 'node:assert/strict'
import {spawnSync} from 'node:child_process'
import {writeFileSync} from 'node:fs'

const run=source=>{
    writeFileSync('fields-test.idl',source)
    const result=spawnSync('./catalog',['--surface','Batch','fields-test.idl'],{encoding:'utf8'})
    if(result.error)throw result.error
    return result
}
const valid=run(`
dictionary Parent { required DOMString _interface; };
dictionary Batch : Parent {
    [Example=(One,Two)] required sequence<DOMString> names;
    DOMString text = "required;=";
    boolean ready = false;
};
partial dictionary Batch { record<DOMString, long> extra = {}; };
`)
assert.equal(valid.status,0,valid.stderr)
assert.deepEqual(valid.stdout.trimEnd().split('\n').map(row=>{
    const [tag,receiver,relation,owner,,,,name,required]=row.split('\t')
    assert.equal(tag,'field')
    assert.equal(receiver,'Batch')
    return [relation,owner,name,required]
}),[
    ['1','Batch','names','true'],['1','Batch','text','false'],
    ['1','Batch','ready','false'],['1','Batch','extra','false'],
    ['3','Parent','interface','true']
])
for(const field of ['required boolean ready = true;', 'long;', 'required required long x;']){
    const bad=run('dictionary Batch { '+field+' };')
    assert.equal(bad.status,1)
    assert.match(bad.stderr,/malformed selected member/)
}
console.log('5 linked fields and 3 malformed fields checked')
