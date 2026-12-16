// Run beside the native catalog in the scratch output directory.
import assert from 'node:assert/strict'
import {spawnSync} from 'node:child_process'
import {writeFileSync} from 'node:fs'

const run=source=>{
    writeFileSync('calls-test.idl',source)
    const result=spawnSync('./catalog',['--surface','Receiver','calls-test.idl'],{encoding:'utf8'})
    if(result.error)throw result.error
    return result
}
const valid=run(`
interface Receiver {
    [SameObject] readonly attribute Promise<DOMString> _interface;
    undefined submit(sequence<record<DOMString, long>> rows, optional double scale = 0.5);
    undefined submit((DOMString or long) first, DOMString... rest);
    undefined event(optional DOMString text = "x,y");
    async_iterable<any>(optional long start = 0);
    getter DOMString item(unsigned long index);
    static undefined clear();
    constructor();
};
`)
assert.equal(valid.status,0,valid.stderr)
assert.deepEqual(valid.stdout.trimEnd().split('\n').map(row=>row.split('\t').slice(7).join(':')),[
    '2:interface:0:0:false','1:submit:1:2:false','1:submit:1:2:true','1:event:0:1:false',
    ...Array(4).fill('0::0:0:false')
])
for(const args of ['long... rest, long tail','long first,','long.. rest']){
    const bad=run('interface Receiver { undefined bad('+args+'); };')
    assert.equal(bad.status,1)
    assert.match(bad.stderr,/malformed selected member/)
}
console.log('8 callable projections and 3 malformed argument lists checked')
