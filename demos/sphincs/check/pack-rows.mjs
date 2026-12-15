// Print a self-contained async function for DevTools on a secure WebGPU page.
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {join} from 'node:path'

const [, , dir, ...order] = process.argv
if (!dir || !['top,lower','lower,top'].includes(order.join(',')))
    throw Error('usage: node pack-rows.mjs DIRECTORY top lower  (or lower top)')
const cases = order.map(name => {
    const read = suffix => readFileSync(join(dir, name+'.'+suffix))
    const plan = JSON.parse(read('plan'))
    const reference = read('expected')
    if (reference.length !== plan[3]*plan[4]*20) throw Error('incorrect output extent')
    const expected = createHash('sha256').update(reference).digest('hex')
    return {name,code:read('wgsl').toString(),plan,expected}
})
const script = readFileSync(new URL('./rows.js',import.meta.url),'utf8')
console.log('async()=>{'+script+'\nreturn measureRows('+JSON.stringify(cases)+')}')
