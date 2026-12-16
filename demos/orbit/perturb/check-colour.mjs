// Independent floating-point transcription of upstream palette.fe
// and perceptual_color at 9409d6b3. Compare in packed Lab and sRGB.
import assert from 'node:assert/strict'
import {load} from './home-oracle.mjs'
const {api}=await load(process.argv[2],'perturb_reference')
const anchors=[[.58,.215,275],[.65,.24,335],[.78,.155,65],[.73,.142,165],[.65,.127,235]]
function palette(sample){
    if(!sample)return [.14,.008,-.018]
    const t=(sample/65536%256)*5/256
    const i=Math.floor(t),u=t-i,e=u*u*(3-2*u)
    const [l,c,h]=anchors[i],[ll,cc,hh]=anchors[(i+1)%5]
    const hue=(h+((hh-h+540)%360-180)*e)*Math.PI/180
    const chroma=c+(cc-c)*e
    return [l+(ll-l)*e,chroma*Math.cos(hue),chroma*Math.sin(hue)]
}
function display([light,a,b]){
    const l=light/4095,x=(a-512)/2048,y=(b-512)/2048
    const p=(l+.3963377774*x+.2158037573*y)**3
    const q=(l-.1055613458*x-.0638541728*y)**3
    const r=(l-.0894841775*x-1.2914855480*y)**3
    const clip=v=>Math.min(1,Math.max(0,v))
    return [4.0767416621*p-3.3077115913*q+.2309699292*r,
        -1.2684380046*p+2.6097574011*q-.3413193965*r,
        -.0041960863*p-.7034186147*q+1.707614701*r].map(clip).map(v=>Math.round(255*clip(
            v<=.0031308?12.92*v:.662002687*v**.5+.684122060*v**.25-.323583601*v**.125-.022541147*v)))
}
let checked=0,labMax=0,rgbMax=0,labDiff=0,rgbDiff=0,combinedMax=0
function compare(sample){
    const [l,a,b]=palette(sample)
    const expected=[Math.round(l*4095),Math.round(a*2048+512),Math.round(b*2048+512)]
    const pixel=api.explorer_lab(sample)>>>0
    const actual=[pixel&4095,pixel>>>12&1023,pixel>>>22]
    const rgba=api.explorer_display(pixel)>>>0
    assert.equal(rgba>>>24,255)
    const rgb=[rgba&255,rgba>>>8&255,rgba>>>16&255]
    const distance=(x,y)=>Math.max(...x.map((v,i)=>Math.abs(v-y[i])))
    const dl=distance(actual,expected),dr=distance(rgb,display(actual))
    labMax=Math.max(labMax,dl)
    rgbMax=Math.max(rgbMax,dr)
    combinedMax=Math.max(combinedMax,distance(rgb,display(expected)))
    if(dl)labDiff++
    if(dr)rgbDiff++
    checked++
}
compare(0)
for(let i=0;i<65536;i++)compare(65536+i*256)
console.log({checked,labMax,rgbMax,combinedMax,labDiff,rgbDiff})
assert.ok(labMax<=1&&rgbMax<=1&&combinedMax<=5)
assert.throws(()=>api.explorer_lab(0xffffffff))
