// Exercise the page controller with layout and preview geometry decoupled.
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
const source=readFileSync(new URL('./controls.js',import.meta.url),'utf8')
let width=448, resize, emit, disconnected=false
const targets=[]
const host={
    canvas:{getContext(){},setAttribute(){},style:{},getBoundingClientRect:()=>({width:width*2})},
    devicePixelRatio:2,getComputedStyle:()=>({width:width+'px'}),
    ResizeObserver:class{
        constructor(fn){resize=fn}
        observe(){}
        disconnect(){disconnected=true}
    },
    initial:[448,320,128,8],inputWords:[],back:{},reset:{},output:{},clock:{sync(){}},
    subscribeInput(_,camera,record,current,fn){emit=fn;return ()=>{}},
    camera:{orbit_next_epoch:n=>n+1n,orbit_is_current:(n,t)=>n===t},
    orbit:{
        level(view,target){
            targets.push(target)
            return Math.min(96-view[3],target>896?2:target>448?1:0)
        },
        focus:()=>[448,320,128,96],
        transition(){throw Error('Stop after selecting resolution')},
        close(){},
    },
}
const page=new Function(...Object.keys(host),source+
    '\nreturn {requestFrame,close,epoch:()=>revision}')(...Object.values(host))
await page.requestFrame()
assert.equal(targets.at(-1),896)
resize()
assert.equal(page.epoch(),1n)
width=448.25
resize()
assert.equal(targets.at(-1),897)
assert.equal(page.epoch(),2n)
await Promise.resolve()
emit(4,0)
await Promise.resolve()
assert.equal(page.epoch(),3n)
resize()
assert.equal(page.epoch(),3n,'precision-capped view already rendered at its own level')
page.close()
const count=targets.length
resize()
assert.equal(targets.length,count)
assert(disconnected)
