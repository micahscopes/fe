// Load compact/check-tile.js first. Evaluate each affine prefix at 0
// and 1 to recover the offset and slope without packed composition.
function prefixReference(input) {
    const output=new Uint32Array(128)
    const pack=(zero,one)=>((zero << 16) | ((one-zero)&65535))>>>0
    for(let start=0;start<64;start+=16){
        let zero=0, one=1
        for(let i=start;i<start+16;i++){
            output[i]=pack(zero,one)
            zero=(Math.imul(input[i],zero)+input[i+64])&65535
            one=(Math.imul(input[i],one)+input[i+64])&65535
        }
        output.fill(pack(zero,one),start+64,start+80)
    }
    return output
}
async function checkPrefix(adjacent,interleaved){
    return [await checkTile(adjacent,prefixReference),await checkTile(interleaved,prefixReference)]
}
