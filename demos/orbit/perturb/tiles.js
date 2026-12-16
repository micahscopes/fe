// Apply the camera's interleaved phase to tiles. At a clipped right
// or bottom edge, shift the physical tile inward and publish only the
// requested suffix. Repeated padding never owns a visible sample.
function tilePhase(side,width,height,first,stride){
    const left=Math.floor((side-width)/2),top=Math.floor((side-height)/2)
    const x0=first%side-left,y0=Math.floor(first/side)-top
    const origins=[],slots=[],lanes=[]
    for(let row=y0;4*row<height;row+=stride){
        const y=top+4*row,sy=Math.min(y,side-4)
        for(let col=x0;4*col<width;col+=stride){
            const x=left+4*col,sx=Math.min(x,side-4)
            const base=origins.length*16
            origins.push(sy*side+sx)
            for(let j=y;j<Math.min(y+4,top+height);j++){
                for(let i=x;i<Math.min(x+4,left+width);i++){
                    slots.push(j*side+i)
                    lanes.push(base+4*(j-sy)+i-sx)
                }
            }
        }
    }
    return {origins:Uint32Array.from(origins),slots,lanes}
}
