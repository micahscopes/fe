import assert from 'node:assert/strict'

// Check the Fe CTFE claim against every graph edge and the actual table.
// Neither a stale certificate nor a mismatched parameter buffer is admissible.
export function checkedPorts(fe,setup,key,params){
    const {command,schedule}=setup[key]
    const mask=fe.graph_identity_ports(command,schedule)>>>0
    assert.equal(fe.graph_identity_ports(command,schedule^1),0)
    if(params) assert.equal(params.length,16*65536*4)
    const one=Number((1n<<32n)%2013265921n)
    for(let port=0;port<32;port++){
        let zero=true,unit=true
        for(let i=0;i<32768;i++){
            const exponent=fe.graph_word(command,schedule,port>>1,i,4+(port&1))>>>0
            if(exponent>=65536) throw Error('invalid graph edge')
            if(exponent!==0) zero=false
            if(params&&params.readUInt32LE((port*32768+i)*4)!==one) unit=false
        }
        assert.equal(zero,!!(mask&(1<<port)),key+' edge '+port)
        if(params) assert.equal(unit,zero,key+' parameter '+port)
    }
    return mask
}
export function layerProgram(ports,start,width){
    const bits=(ports>>>(2*start))&((1<<(2*width))-1)
    const helpers=Array.from({length:width},(_,k)=>{
        const pair=(bits>>>(2*k))&3
        assert.notEqual(pair,2)
        return ['nt_weighted','nt_left_unit',null,'nt_units'][pair]
    })
    return {bits,entry:helpers.join(',')}
}
