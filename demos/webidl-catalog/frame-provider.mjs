// Project only the two linked Window mixin operations used by the clock.
// Run from the pinned Webref directory, with the Fe catalog's Window TSV.
import assert from 'node:assert/strict'
import {readFileSync,writeFileSync} from 'node:fs'
import {join} from 'node:path'

const [batch,out]=process.argv.slice(2)
const rows=readFileSync(batch,'utf8').trimEnd().split('\n').map(line=>line.split('\t'))
const html=readFileSync('idl/html.idl')
assert.match(html.toString(),/^callback FrameRequestCallback = undefined \(DOMHighResTimeStamp time\);$/m)
function operation(name,signature){
    const candidates=rows.filter(row=>row[1]==='Window'&&row[8]===name)
    assert.equal(candidates.length,1,name)
    const [tag,type,relation,owner,file,begin,end,...metadata]=candidates[0]
    assert.deepEqual([tag,type,relation,owner,file],['surface','Window','2','AnimationFrameProvider','idl/html.idl'])
    assert.deepEqual(metadata,['1',name,'1','1','false'])
    const source=html.subarray(Number(begin),Number(end)).toString()
    assert.equal(source,signature)
    return {name:metadata[1],source}
}
const request=operation('requestAnimationFrame','unsigned long requestAnimationFrame(FrameRequestCallback callback);')
const cancel=operation('cancelAnimationFrame','undefined cancelAnimationFrame(unsigned long handle);')
const src='interface Window { '+request.source+' '+cancel.source+' };'
const banner='// Generated from Window via webidl-catalog/frame-provider.mjs.\n'
writeFileSync(join(out,'frame_idl.fe'),banner+'pub const WINDOW: [u8; '+src.length+'] = b"'+src+'"\n')
writeFileSync(join(out,'frame-host.js'),banner+
    'function frameProvider(scope){\n    return {\n'+
    '        request:callback=>scope.'+request.name+'(callback),\n'+
    '        cancel:handle=>scope.'+cancel.name+'(handle),\n    }\n}\n')
