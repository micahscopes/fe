// Independent direct interval iteration with 256 fractional bits. No
// perturbations or reference samples. Outward rounding after each step.
const unit=1n<<256n
const abs=x=>x<0n?-x:x
const floor=x=>x>>256n
const ceil=x=>-floor(-x)
function coordinate(view,at) {
    const hi=view[at+3]
    let x=BigInt(hi&0x7fffffff)
    for(let i=2;i>=0;i--)x=x*4294967296n+BigInt(view[at+i])
    return (hi>=0x80000000?-x:x)<<160n
}
function square(a,b) {
    const x=a*a,y=b*b
    return [a<=0n&&b>=0n?0n:x<y?x:y,x>y?x:y]
}
function oracle(re,im,budget) {
    let a=0n,b=0n,c=0n,d=0n
    let [xl,xh,yl,yh]=[0n,0n,0n,0n]
    for(let step=1;step<=budget;step++) {
        const products=[a*c,a*d,b*c,b*d]
        const lo=products.reduce((x,y)=>x<y?x:y)
        const hi=products.reduce((x,y)=>x>y?x:y)
        a=floor(xl-yh)+re
        b=ceil(xh-yl)+re
        c=floor(2n*lo)+im
        d=ceil(2n*hi)+im
        ;[xl,xh]=square(a,b)
        ;[yl,yh]=square(c,d)
        if(xl+yl>4n*unit*unit)return step
        if(xh+yh>4n*unit*unit)throw Error('Oracle straddled threshold at '+step)
    }
    return 0
}
const frames=[]
globalThis.orbitTrial ??= {}
globalThis.orbitTrial.frames=frames
const still=[48,32,32,5,0,0,0xc0000000,0x80000000,0,0,0,0]
for(const [name,view,cap] of [
    ['overview',still],
    ['short',[13,9,12,4,...still.slice(4)],1],
    ['tie',[1,1,12,32,0,0,0,0x80000002,0,0,0,0]],
    ['near-tie',[1,1,10,32,0,0,0,1,1,0,0,0]],
    ['boundary',[49,31,64,10,0,0,0xc0000000,0x80000000,0,0,0x19000000,0]],
    ['specified',[224,160,128,7,...still.slice(4)]],
]) {
    globalThis.orbitTrial.current={name}
    const start=performance.now()
    const {width,height,counts,colours,retries,prefix}=await orbit.frame(view,cap,(i,retries)=>globalThis.orbitTrial.current={name,i,retries})
    const ms=performance.now()-start
    globalThis.orbitTrial.current={name,retries,prefix,ms}
    if(name==='short'&&retries!==0)throw Error('Short prefix failed to rebase')
    if(name==='near-tie'&&retries!==1)throw Error('Ambiguous tie did not retry')
    let escaped=0
    const re=coordinate(view,4), im=coordinate(view,8), half=unit>>BigInt(view[3])
    for(let i=0;i<counts.length;i++) {
        const x=re+BigInt(2*(i%width)+1-width)*half
        const y=im-BigInt(2*Math.floor(i/width)+1-height)*half
        const expected=oracle(x,y,view[2])
        if(counts[i]!==expected)throw Error(name+' pixel '+i+' got '+counts[i]+' expected '+expected)
        if(expected)escaped++
        if((colours[i]>>>24)!==255)throw Error('Missing alpha')
    }
    if(name==='specified') {
        for(const [i,words] of [counts,colours].entries()) {
            const digest=await crypto.subtle.digest('SHA-256',words)
            const hex=Array.from(new Uint8Array(digest),n=>n.toString(16).padStart(2,'0')).join('')
            if(hex!==fixture[i])throw Error('Fixture mismatch '+i+' '+hex)
        }
    }
    frames.push({name,checked:counts.length,escaped,retries,prefix,ms})
}
return {vendor:orbit.vendor,architecture:orbit.architecture,frames}
