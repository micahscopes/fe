// Compare the unmodified Wasm builds before testing any shader lowering.
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import {checkWasm as orders} from './check-ordered.mjs'
import {checkWasm as objects} from './check-objects.mjs'
import {checkWasm as butterfly} from './check-butterfly.mjs'
import {checkWasm as transform} from './check-transform.mjs'

const dirs = process.argv.slice(2)
if (![1,5].includes(dirs.length))
    throw Error('Expected OUT or individual fault, ordered, objects, butterfly, transform directories')
const load = (n,name)=>readFileSync(join(dirs[n]??dirs[0],name+'.wasm'))
const scalar = load(0,'fault')
for (const name of ['add_first','index_first']) console.log(await orders(scalar,name))
console.log(await orders(load(1,'ordered'),'checked_pair'))
console.log(await objects(load(2,'objects')))
console.log('Butterflies',await butterfly(load(3,'sona_butterfly')))
console.log('Spectrum words',await transform(load(4,'sona_transform')))
