// Validate the complete calibration before replay. A rebuilt Wasm may
// change its implementation, but every physical witness must still agree.
import assert from 'node:assert/strict'

export function calibrated(profile,hashes,frontier,fe){
    assert.equal(profile.vendor,'amd')
    assert.equal(profile.architecture,'rdna-3')
    assert.equal(profile.n,65536)
    assert.equal(profile.resident,true)
    const {wasm,...shaders}=hashes
    assert.deepEqual(profile.hashes,shaders,'Remeasure changed shader')
    assert.equal(frontier.length,36)
    assert.equal(profile.rows.length,36)
    const prices=frontier.map(({steps},i)=>{
        const {key,spanNs}=profile.rows[i]
        const identity=steps.reduce((k,s,j)=>k+(8*s.width+s.tiles)*64**j,0)
        assert.equal(key,identity,'Changed physical cover')
        assert.equal(spanNs.length,30)
        assert.ok(spanNs.every(n=>Number.isSafeInteger(n)&&n>0&&n<=0xffffffff))
        const sorted=spanNs.slice().sort((a,b)=>a-b)
        const median=Math.round((sorted[14]+sorted[15])/2)
        assert.equal(median,fe.snapshot_ns(i),'Stale Fe measurement')
        return median
    })
    assert.equal(fe.snapshot_ns(36),0)
    assert.equal(fe.snapshot_choice(63),36)
    const plans={}
    for(const cap of [64,128,256]){
        const eligible=frontier.map((p,i)=>i).filter(i=>frontier[i].steps.every(s=>64*s.tiles<=cap))
        const best=price=>eligible.reduce((a,b)=>price(b)<price(a)?b:a)
        const choice=fe.snapshot_choice(cap)
        assert.equal(choice,best(i=>prices[i]),'Incorrect Fe choice')
        assert.equal(fe.snapshot_choice(2*cap-1),choice)
        const model=best(i=>frontier[i].cost)
        plans['model'+cap+'@exposed']=frontier[model]
        plans['trained'+cap+'@exposed']={...frontier[choice],cost:prices[choice]}
    }
    return plans
}
