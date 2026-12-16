// Independent timing control for a natural-order 65536-point BabyBear NTT.
// Four strided 256-point Stockham transforms in parallel. Each lane holds
// one full radix-four butterfly. The intermediate matrix is transposed.
@group(0) @binding(0) var<storage,read> src: array<u32>;
@group(0) @binding(1) var<storage,read_write> dst: array<u32>;
@group(0) @binding(2) var<storage,read> params: array<u32>;
@group(1) @binding(0) var<storage,read_write> status: atomic<u32>;
var<workgroup> even: array<u32,1024>;
var<workgroup> odd: array<u32,1024>;
const P = 2013265921u;

fn add(x:u32,y:u32)->u32 {
    let a=x+y;
    return select(a,a-P,a>=P);
}
fn sub(x:u32,y:u32)->u32 {
    return select(x-y,x-y+P,x<y);
}
fn high(x:u32,y:u32)->u32 {
    let a=x&65535u;
    let b=x>>16u;
    let c=y&65535u;
    let d=y>>16u;
    let e=a*d+((a*c)>>16u);
    let f=b*c+(e&65535u);
    return b*d+(e>>16u)+(f>>16u);
}
// Roots are Montgomery residues. The coefficients stay canonical.
fn weight(x:u32,k:u32)->u32 {
    let y=params[1u+k];
    let q=(x*y)*(2u-P);
    return sub(high(x,y),high(q,P));
}
fn butterfly(x:vec4u)->vec4u {
    let a=add(x.x,x.z);
    let b=sub(x.x,x.z);
    let c=add(x.y,x.w);
    let d=weight(sub(x.y,x.w),16384u);
    return vec4u(add(a,c),add(b,d),sub(a,c),sub(b,d));
}
fn stage(x:vec4u,k:u32)->vec4u {
    return butterfly(vec4u(x.x,weight(x.y,k),weight(x.z,2u*k),weight(x.w,3u*k)));
}
@compute @workgroup_size(256)
fn main(@builtin(local_invocation_index) id:u32,@builtin(workgroup_id) wg:vec3u,
        @builtin(num_workgroups) groups:vec3u) {
    if any(groups!=vec3u(64,1,1)) || arrayLength(&src)<65536u ||
        arrayLength(&dst)<65536u || arrayLength(&params)<65537u {
        atomicStore(&status,50u);
        return;
    }
    let t=id>>2u;
    let col=4u*wg.x+(id&3u);
    let base=256u*t+col;
    let slot=256u*(id&3u);
    let p=slot+t;
    let x=butterfly(vec4u(src[base],src[base+16384u],src[base+32768u],src[base+49152u])%vec4u(P));
    for(var i=0u;i<4u;i++){even[slot+4u*t+i]=x[i];}
    workgroupBarrier();
    let y=stage(vec4u(even[p],even[p+64u],even[p+128u],even[p+192u]),(t&3u)<<12u);
    for(var i=0u;i<4u;i++){odd[slot+16u*(t>>2u)+(t&3u)+4u*i]=y[i];}
    workgroupBarrier();
    let z=stage(vec4u(odd[p],odd[p+64u],odd[p+128u],odd[p+192u]),(t&15u)<<10u);
    for(var i=0u;i<4u;i++){even[slot+64u*(t>>4u)+(t&15u)+16u*i]=z[i];}
    workgroupBarrier();
    let w=stage(vec4u(even[p],even[p+64u],even[p+128u],even[p+192u]),t<<8u);
    for(var i=0u;i<4u;i++){
        let k=t+64u*i;
        if params[0]==0u { dst[256u*col+k]=weight(w[i],col*k); }
        else if params[0]==8u { dst[256u*k+col]=w[i]; }
        else { atomicStore(&status,50u); }
    }
}
