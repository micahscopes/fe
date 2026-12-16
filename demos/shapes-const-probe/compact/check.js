// External DevTools fixture. Independent radix-two BigInt reference and
// direct coefficients. The deployed application must not depend on this file.
function reference(xs) {
    const n = xs.length, p = 2013265921n
    function power(base, exp) {
        let result = 1n
        for (;exp;exp >>= 1n, base = base*base%p) {
            if (exp & 1n) result = result*base%p
        }
        return result
    }
    const root = power(31n,(p-1n)/BigInt(n))
    if (power(root,BigInt(n/2)) !== p-1n) throw Error('order')
    const ys = Array(n)
    for (let i=0,j=0;i<n;i++) {
        ys[j] = BigInt(xs[i])%p
        let bit = n>>1
        while (j & bit) { j ^= bit; bit >>= 1 }
        j ^= bit
    }
    for (let span=2;span<=n;span*=2) {
        const step = power(root,BigInt(n/span))
        for (let base=0;base<n;base+=span) {
            let w = 1n
            for (let i=base;i<base+span/2;i++) {
                const a = ys[i], b = ys[i+span/2]*w%p
                ys[i] = (a+b)%p
                ys[i+span/2] = (a+p-b)%p
                w = w*step%p
            }
        }
    }
    const selected = n<=256 ? Array.from(xs.keys()) : [0,1,2,17,255,256,8191,n/2,n-1]
    for (const k of selected) {
        const step = power(root,BigInt(k))
        let sum=0n,w=1n
        for (const x of xs) { sum += w*BigInt(x); w = w*step%p }
        if (sum%p !== ys[k]) throw Error('reference disagrees at '+k)
    }
    return Uint32Array.from(ys, Number)
}

// Match the constant input in the published CUDA harness. For a separate
// correctness gate, perturb one element. Linearity gives a dense spectrum
// n*delta(k,0) + omega^k. This avoids a multi-million-element boxed FFT.
function scalingInputs(n) {
    const p=2013265921n
    let root=1n
    for(let a=31n,k=(p-1n)/BigInt(n);k;k>>=1n,a=a*a%p) if(k&1n) root=root*a%p
    const ones=new Uint32Array(n).fill(1)
    const edit=ones.slice()
    edit[1]=2
    const dc=new Uint32Array(n)
    dc[0]=n
    const dense=dc.slice()
    let w=1n
    for(let i=0;i<n;i++,w=w*root%p) dense[i]+=Number(w)
    if(w!==1n||dense[n/2]!==Number(p-1n)) throw Error('root order')
    return {inputs:[edit,ones],wants:[dense,dc]}
}

function variedInputs(n) {
    return [
        Uint32Array.from({length:n},(_,i)=>Math.imul(i+1,2654435761)>>>0),
        Uint32Array.from({length:n},(_,i)=>i===n-3?1:0),
        Uint32Array.from({length:n},(_,i)=>[0,1,2013265920,2013265921,4294967295][i%5]),
    ]
}

async function check(shaders, n, repeats, scaling=false, resident=false, request=null, digitShader=null) {
    if (request && (scaling || repeats!==0 || request.input.length!==n || Object.keys(shaders).length!==1))
        throw Error('one transform required per worker request')
    const adapter = await navigator.gpu.requestAdapter()
    const {vendor,architecture} = adapter.info
    if(digitShader?.calibrated&&(vendor!=='amd'||architecture!=='rdna-3'))
        throw Error('Wrong adapter for snapshot calibration')
    const device = await adapter.requestDevice({requiredFeatures:['timestamp-query']})
    const log = {vendor,architecture,n,resident,compileMs:{},setup:{},samples:[]}
    const U=GPUBufferUsage, bytes=4*(n+1)
    const buffer=(size,usage)=>device.createBuffer({size,usage})
    const depth=Math.log2(n)
    try {
        const data = [0,1].map(()=>buffer(bytes,U.COPY_SRC|U.COPY_DST|U.STORAGE))
        const status = buffer(4,U.COPY_SRC|U.COPY_DST|U.STORAGE)
        const command = buffer(4,U.STORAGE|U.COPY_DST)
        const queries = device.createQuerySet({type:'timestamp',count:2*depth})
        const times = buffer(16*depth,U.QUERY_RESOLVE|U.COPY_SRC)
        const layers=buffer(4*(depth+5),U.COPY_SRC|U.COPY_DST)
        device.queue.writeBuffer(layers,0,Uint32Array.from({length:depth+5},(_,i)=>i<depth?i:1<<(i-depth)))
        const snapshot = bytes+24*depth
        const saved=digitShader?.snapshots?buffer(bytes,U.COPY_SRC|U.COPY_DST|U.STORAGE):null
        const read = buffer(snapshot+(Object.keys(shaders).some(s=>s.endsWith("@exposed"))?4*n:0),U.COPY_DST|U.MAP_READ)
        const names = Object.keys(shaders)
        const programs = []
        for (const name of names) {
            const start=performance.now()
            const module=device.createShaderModule({code:shaders[name]})
            const pipeline=await device.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint:'main'}})
            log.compileMs[name]=performance.now()-start
            const group=(index,bs)=>device.createBindGroup({
                layout:pipeline.getBindGroupLayout(index),
                entries:bs.map((buffer,binding)=>({binding,resource:{buffer}})),
            })
            const statusGroup=group(1,[status])
            let layer=command
            const policy=name.split('@')[2]
            const square=['resident','sync','download','roundtrip'].includes(policy)
            if(square && (name.split('@')[1]!=='measured'||!resident||request||scaling||n!==65536))
                throw Error('invalid square profile')
            const mode=name.split('@')[1]
            const layout=name.split('@')[0]
            const pair=/^pair([124])([124])$/.exec(layout)
            const plan=digitShader?.plans?.[name]
            const cached=!!plan || !!pair || ['cached','cached2','cached4'].includes(layout)
            const tiles=layout==='cached4'?4:layout==='cached2'?2:1
            const cooperative=cached || name.startsWith('digit@')
            const tileSource=typeof digitShader==='string' ? (cached?null:digitShader) :
                digitShader?.byName?.[name] ?? digitShader?.[plan||pair?'cached':cached?layout:'digit']
            const calibration=!!plan || cached && /^s[1247]+$/.test(mode)
            if(cooperative && (!resident || !tileSource || n!==65536 || (!calibration && !['measured','exposed','joint'].includes(mode))))
                throw Error('invalid exchange profile')
            const interval=!plan && (mode==='joint'||mode==='exposed'||mode==='measured'||mode==='sensitivity')
            let sequence=plan?plan.steps.map(s=>s.width):!interval&&mode?.startsWith('s') ? [...mode.slice(1)].map(Number) : null
            if(sequence && (!resident || sequence.some(x=>![1,2,4].includes(x) && !(calibration && x===7)) ||
                sequence.reduce((x,y)=>x+y,0)!==depth)) throw Error('invalid segmentation')
            const auto=interval||mode==='gpu'||mode==='host'
            let cut=auto||sequence?1:Number(mode||1)
            if(![1,2,4].includes(cut)||depth%cut) throw Error('invalid cut')
            if(name.includes('@')) {
                layer=buffer(bytes+(auto||sequence||cut>1?4:0),U.STORAGE|U.COPY_SRC|U.COPY_DST)
                const t=performance.now()
                const opcode=mode==='joint'?0xfffffff6:plan?0xffffffff:cooperative&&!calibration?(mode==='exposed'?0xfffffff7:0xfffffff8):mode==='exposed'?0xfffffff9:mode==='measured'?0xfffffffb:mode==='sensitivity'?0xfffffffa:mode==='gpu'?0xfffffffe:mode==='host'?0xfffffffd:0xffffffff
                device.queue.writeBuffer(command,0,new Uint32Array([opcode]))
                const enc=device.createCommandEncoder()
                enc.clearBuffer(status)
                const pass=enc.beginComputePass({timestampWrites:{
                    querySet:queries,beginningOfPassWriteIndex:0,endOfPassWriteIndex:1}})
                pass.setPipeline(pipeline)
                pass.setBindGroup(0,group(0,[data[0],layer,command]))
                pass.setBindGroup(1,statusGroup)
                pass.dispatchWorkgroups(Math.ceil(n/128))
                pass.end()
                enc.resolveQuerySet(queries,0,2,times,0)
                enc.copyBufferToBuffer(times,0,read,0,16)
                enc.copyBufferToBuffer(status,0,read,16,4)
                if(auto) enc.copyBufferToBuffer(layer,bytes,read,20,4)
                enc.copyBufferToBuffer(layer,4,read,24,n*4)
                device.queue.submit([enc.finish()])
                await read.mapAsync(GPUMapMode.READ)
                const mapped=read.getMappedRange()
                const [begin,end]=new BigUint64Array(mapped,0,2)
                log.setup[name]={ns:Number(end-begin),ms:performance.now()-t}
                if(new Uint32Array(mapped,16,1)[0]) throw Error(name+' table fault')
                if(interval) {
                    let word=new Uint32Array(mapped,20,1)[0]
                    log.setup[name].command=opcode
                    log.setup[name].schedule=word
                    sequence=[]
                    let total=0
                    while(word) {
                        const tag=word&3
                        if(!tag) throw Error('missing interval')
                        const width=cooperative&&tag===3 ? 7 : 1<<(tag-1)
                        sequence.push(width)
                        total+=width
                        word>>>=2
                    }
                    if(total!==depth) throw Error('incomplete schedule')
                    if((mode==='exposed'||name.endsWith('@exposed')) && (!resident || sequence[0]!==1)) throw Error('missing first publication')
                    log.setup[name].steps=sequence
                } else if(auto) {
                    const radix=new Uint32Array(mapped,20,1)[0]
                    if((radix!==2&&radix!==4&&radix!==16)||depth%Math.log2(radix)) throw Error('unexpected planned radix '+radix)
                    cut=Math.log2(radix)
                    log.setup[name].cut=cut
                }
                const got=new Uint32Array(mapped,24,n)
                const p=2013265921n
                let root=1n
                for(let a=31n,k=(p-1n)/BigInt(n);k;k>>=1n,a=a*a%p) if(k&1n) root=root*a%p
                for(let i=0,w=1n;i<n;i++,w=w*root%p)
                    if(got[i]!==Number((w<<32n)%p)) throw Error(name+' table entry '+i)
                read.unmap()
                if(!auto&&cut>1) device.queue.writeBuffer(layer,bytes,new Uint32Array([1<<cut]))
            }
            let position=0
            const steps=(sequence||Array(depth/cut).fill(cut)).map(width=>{
                const begin=position
                position+=width
                return {begin,width}
            })
            if(plan){
                for(const [i,step] of steps.entries()){
                    const {start,groups,publish}=plan.steps[i]
                    if(start!==step.begin||publish!==(i===steps.length-1?2:i===0&&mode==='exposed'?1:0))
                        throw Error('inconsistent Fe launch')
                    if(step.width===7?![128,256,512].includes(groups):groups!==1024/(1<<step.width))
                        throw Error('wrong Fe dispatch extent')
                    step.count=groups
                }
                if(mode==='exposed'&&steps[0].width!==1)throw Error('missing snapshot')
                log.setup[name].plan=plan
            }
            if(cooperative) {
                if(!sequence.includes(7)) throw Error('exchange never selected')
                const exchanges=steps.filter(step=>step.width===7)
                if(pair && exchanges.length!==2) throw Error('expected two exchanges')
                const compiled=new Map()
                for(const [i,step] of exchanges.entries()) {
                    const count=plan?512/step.count:pair?Number(pair[i+1]):tiles
                    if(!compiled.has(count)) {
                        const source=plan||pair?digitShader[count===1?'cached':'cached'+count]:tileSource
                        if(!source) throw Error('missing exchange shader')
                        if(plan&&!source.includes('@workgroup_size('+64*count+')'))
                            throw Error('wrong tile kernel')
                        const before=performance.now()
                        const module=device.createShaderModule({code:source})
                        const tile=await device.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint:'main'}})
                        log.compileMs[name]+=performance.now()-before
                        const bind=(index,bs)=>device.createBindGroup({
                            layout:tile.getBindGroupLayout(index),
                            entries:bs.map((buffer,binding)=>({binding,resource:{buffer}})),
                        })
                        compiled.set(count,{tiles:count,pipeline:tile,statusGroup:bind(1,[status]),
                            groups:[bind(0,[data[0],data[1],layer]),bind(0,[data[1],data[0],layer])]})
                    }
                    step.digit=compiled.get(count)
                }
                if(pair) log.setup[name].counts=exchanges.map(step=>step.digit.tiles)
            }
            // The control shares the checked Fe root table and the same
            // upload, timing, fault and readback path as the generated NTT.
            if(layout==='radix4') {
                if(n!==65536 || mode!=='1' || !resident || !digitShader?.radix4)
                    throw Error('invalid radix-four control')
                const before=performance.now()
                const variant=digitShader.radix4[policy]
                if(!variant)throw Error("missing radix-four variant")
                if(!!variant.snapshot!==name.endsWith('@exposed')||variant.snapshot&&!saved)
                    throw Error('snapshot binding mismatch')
                const build=async (code,copy=false)=>{
                    const threads=Number(/@workgroup_size\((\d+)\)/.exec(code)?.[1])
                    if(![64,128,256].includes(threads))throw Error('invalid register grid size')
                    const module=device.createShaderModule({code})
                    const hand=await device.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint:'main'}})
                    const bind=(index,bs)=>device.createBindGroup({
                        layout:hand.getBindGroupLayout(index),
                        entries:bs.map((buffer,binding)=>({binding,resource:{buffer}})),
                    })
                    const kernel={pipeline:hand,statusGroup:bind(1,[status]),
                        groups:copy?[bind(0,[data[0],data[1],layer,saved])]:
                            [bind(0,[data[0],data[1],layer]),bind(0,[data[1],data[0],layer])]}
                    return {hand:kernel,count:n/(4*threads),threads}
                }
                const cut=variant.cut??8
                if(![6,8,10].includes(cut))throw Error('invalid register cut')
                const first=await build(variant.first??variant,variant.snapshot)
                const second=variant.second?await build(variant.second):first
                log.compileMs[name]+=performance.now()-before
                steps.splice(0,steps.length,{begin:0,width:cut,copy:variant.snapshot,...first},{begin:cut,width:16-cut,...second})
                log.setup[name].threads=variant.second?[first.threads,second.threads]:first.threads
                sequence=[cut,16-cut]
                log.setup[name].steps=sequence
            }
            const boundary=steps.length
            if(square) {
                const launches=digitShader.launches(log.setup[name].schedule)
                if(launches.length!==2*boundary+1||launches.length>depth)throw Error('invalid composition')
                const module=device.createShaderModule({code:digitShader.square16})
                const point=await device.createComputePipelineAsync({layout:'auto',compute:{module,entryPoint:'main'}})
                const bind=(index,bs)=>device.createBindGroup({layout:point.getBindGroupLayout(index),
                    entries:bs.map((buffer,binding)=>({binding,resource:{buffer}}))})
                const squareKernel={pipeline:point,statusGroup:bind(1,[status]),
                    groups:[bind(0,[data[0],data[1]]),bind(0,[data[1],data[0]])]}
                const passes=launches.map(([begin,width,count],k)=>{
                    if(k===boundary) {
                        if(begin||width||count!==n/64) throw Error('invalid pointwise launch')
                        return {begin,width,count,point:squareKernel}
                    }
                    const ref=steps[k<boundary?k:k-boundary-1]
                    const expected=width===7?n/(128*ref.digit.tiles):n/(64*(1<<width))
                    if(ref.begin!==begin||ref.width!==width||count!==expected)throw Error('changed cover')
                    return {...ref,count}
                })
                steps.splice(0,boundary,...passes)
                log.setup[name].launches=launches
            }
            programs.push({pipeline,statusGroup,layer,steps,sequence,square,policy,boundary,
                groups:[group(0,[data[0],data[1],layer]),group(0,[data[1],data[0],layer])]})
        }
        const guard = 0xdeadbeef
        const seed = new Uint32Array(n+1).fill(guard)
        const inputs = request ? [request.input] : scaling ? [] : variedInputs(n)
        const wants=request ? [] : inputs.map(reference)
        if(scaling) {
            const vectors=scalingInputs(n)
            inputs.push(...vectors.inputs)
            wants.push(...vectors.wants)
            log.input='ones, perturbed warmup'
        }
        const squared=programs.some(p=>p.square)?inputs.map((xs,i)=>squareReference(xs,wants[i])):[]
        for(let round=0;round<=repeats;round++) {
            const index=scaling?Math.min(1,round):round%inputs.length
            for(let j=0;j<names.length;j++) {
                const i=(round+j)%names.length,name=names[i]
                const {layer,steps,sequence,square,policy,boundary}=programs[i]
                const start=performance.now()
                device.queue.writeBuffer(data[0],0,seed)
                device.queue.writeBuffer(data[0],0,inputs[index])
                device.queue.writeBuffer(data[1],0,seed)
                if(saved)device.queue.writeBuffer(saved,0,seed)
                let ns=0
                const passes=steps.length, split=square&&policy!=='resident'
                const expected=square?squared[index]:wants[index]
                let spanTotal=0, checkpoint=null
                const durations=[]
                for(let first=0;first<passes;) {
                    const batch=!resident?1:split&&first===0?boundary:passes-first
                    const enc=device.createCommandEncoder()
                    for(let k=0;k<batch;k++) {
                        const step=first+k
                        const {begin,width,digit,point,count,hand}=steps[step]
                        if(!point) enc.copyBufferToBuffer(layers,4*begin,layer,0,4)
                        if(!point && !hand && sequence && width!==7) enc.copyBufferToBuffer(layers,4*(depth+width),layer,bytes,4)
                        enc.clearBuffer(status)
                        const pass=enc.beginComputePass({timestampWrites:{
                            querySet:queries,beginningOfPassWriteIndex:2*k,endOfPassWriteIndex:2*k+1}})
                        const {pipeline,statusGroup,groups}=point??hand??(width===7?digit:programs[i])
                        pass.setPipeline(pipeline)
                        pass.setBindGroup(0,groups[step%2])
                        pass.setBindGroup(1,statusGroup)
                        pass.dispatchWorkgroups(count??(width===7?n/(128*digit.tiles):Math.ceil(n/(64*(1<<width)))))
                        pass.end()
                        if(step===0 && name.endsWith('@exposed')){
                            const published=steps[step].copy?saved:data[1]
                            enc.copyBufferToBuffer(published,0,read,snapshot,n*4)
                            if(saved)enc.copyBufferToBuffer(published,n*4,read,snapshot-4,4)
                        }
                        // Snapshot each pass before reusing its buffers. A fault
                        // invalidates the entire private result before publication.
                        const offset=16*batch+8*k
                        enc.copyBufferToBuffer(status,0,read,offset,4)
                        enc.copyBufferToBuffer(data[1-step%2],n*4,read,offset+4,4)
                    }
                    enc.resolveQuerySet(queries,0,2*batch,times,0)
                    enc.copyBufferToBuffer(times,0,read,0,16*batch)
                    const last=first+batch===passes
                    const download=split&&!last&&policy!=='sync'
                    if(last||download) enc.copyBufferToBuffer(data[(first+batch)%2],0,read,24*batch,n*4)
                    device.queue.submit([enc.finish()])
                    const mappedSize=24*batch+(last||download?n*4:0)+(last&&name.endsWith('@exposed')?snapshot-24*batch:0)
                    await read.mapAsync(GPUMapMode.READ,0,mappedSize)
                    const mapped=read.getMappedRange(0,mappedSize)
                    const ms=performance.now()-start
                    const ticks=new BigUint64Array(mapped,0,2*batch)
                    spanTotal+=Number(ticks[ticks.length-1]-ticks[0])
                    for(let k=0;k<batch;k++) {
                        durations.push(Number(ticks[2*k+1]-ticks[2*k]))
                        const [fault,sentinel]=new Uint32Array(mapped,16*batch+8*k,2)
                        if(fault || sentinel!==guard)
                            throw Error(name+' layer ' +steps[first+k].begin+' fault '+fault+' guard '+sentinel)
                        ns+=Number(ticks[2*k+1]-ticks[2*k])
                    }
                    if(download) {
                        checkpoint=new Uint32Array(mapped,24*batch,n).slice()
                        if(policy==='roundtrip') device.queue.writeBuffer(data[boundary%2],0,checkpoint)
                    }
                    if(last) {
                        if(checkpoint) for(let k=0;k<n;k++)
                            if(checkpoint[k]!==wants[index][k])throw Error('checkpoint '+k)
                        if(name.endsWith('@exposed')) {
                            if(saved&&new Uint32Array(mapped,snapshot-4,1)[0]!==guard)
                                throw Error(name+' publication guard')
                            const first=new Uint32Array(mapped,snapshot,n), p=2013265921
                            for(let j=0;j<n/2;j++) {
                                const a=inputs[index][j]%p,b=inputs[index][j+n/2]%p
                                if(first[2*j] !== (a+b)%p || first[2*j+1] !== (a+p-b)%p)
                                    throw Error(name+' publication '+j)
                            }
                            if(request) log.snapshot=first.slice()
                            log.setup[name].checkedPublishedWords=n
                        }
                        const got=new Uint32Array(mapped,24*batch,n)
                        if(request) log.result=got.slice()
                        else for(let k=0;k<n;k++) if(got[k]!==expected[k])
                            throw Error(name+' coefficient '+k+': '+got[k]+' expected '+expected[k])
                        const spanNs=resident?spanTotal:null
                        const passNs=sequence&&resident?durations:undefined
                        log.samples.push({name,round,index,ns,ms,spanNs,passNs})
                    }
                    read.unmap()
                    first+=batch
                }
            }
        }
        return log
    } finally { device.destroy() }
}

// Collect the inputs to layout_report.py in small batches. Offset 10
// measures all starts of the private widths, including the leading pair.
async function calibrateLayouts(kernel, layouts, offset) {
    if (![0,2,4,6,8,10].includes(offset)) throw Error('calibration offset')
    const entries = {}
    if (offset < 10) {
        for (let start=offset;start<offset+2;start++) {
            for (const key of ['cached','cached2','cached4'])
                entries[key+'@s'+'1'.repeat(start)+'7'+'1'.repeat(9-start)]=kernel
        }
    } else {
        for (const width of [1,2,4]) for (let i=0;i<width;i++)
            entries['private@s'+'1'.repeat(i)+String(width).repeat(Math.floor((16-i)/width))+
                '1'.repeat((16-i)%width)]=kernel
    }
    const r=await check(entries,65536,15,false,true,null,layouts)
    return [r.vendor,r.architecture,r.samples.filter(s=>s.round).map(s=>[s.name,s.passNs,s.spanNs-s.ns])]
}

// Two independent exchange choices on Fe's selected cover.
async function compareTiles(b65536, layouts, mode, reverse=false) {
    if(!['measured','exposed'].includes(mode)) throw Error('unknown reader')
    const names=['11','12','14','21','22','24','41','42','44'].map(x=>'pair'+x+'@'+mode)
    if(reverse) names.reverse()
    const r=await check(Object.fromEntries(names.map(n=>[n,b65536])),65536,27,false,true,null,layouts)
    return [r.vendor,r.architecture,r.setup,
        r.samples.filter(s=>s.round).map(s=>[names.indexOf(s.name),s.round,s.ns,s.spanNs,s.ms])]
}

// Independent inverse via forward transform, reversal on the output,
// and Fermat inversion. Check selected outputs by direct convolution.
function squareReference(xs,spectrum) {
    const p=2013265921n,n=xs.length
    let norm=1n
    for(let a=BigInt(n),e=p-2n;e;e>>=1n,a=a*a%p) if(e&1n)norm=norm*a%p
    const back=reference(Uint32Array.from(spectrum,x=>Number(BigInt(x)**2n%p)))
    const result=Uint32Array.from(back,(_,k)=>Number(BigInt(back[(n-k)%n])*norm%p))
    for(const k of [0,1,31,255,n/2,n-1]) {
        let sum=0n
        for(let i=0;i<n;i++)sum+=BigInt(xs[i])*BigInt(xs[(n+k-i)%n])
        if(sum%p!==BigInt(result[k]))throw Error('direct square '+k)
    }
    return result
}

async function compareSquare(b65536,cached4,square16,encoded,reverse=false,repeats=24) {
    const words=[]
    const {instance:{exports:fe}}=await WebAssembly.instantiate(
        Uint8Array.from(atob(encoded),x=>x.charCodeAt(0)),{env:{receive_input(){throw Error('Unexpected input vector')},
            __fe_revert(){throw Error('revert')},sys_wasm_log_u64(x){words.push(Number(x))}}})
    if(fe.square_launches(0)!==0||words.length)throw Error('accepted empty plan')
    function launches(plan) {
        words.length=0
        const n=fe.square_launches(plan)
        if(n<=0||words.length!==3*n)throw Error('invalid plan')
        return Array.from({length:n},(_,i)=>words.slice(3*i,3*i+3))
    }
    const policies=['resident','sync','download','roundtrip']
    if(reverse)policies.reverse()
    const programs=Object.fromEntries(policies.map(p=>['cached4@measured@'+p,b65536]))
    return check(programs,65536,repeats,false,true,null,{cached4,square16,launches})
}

// Fixed pairs isolate the shape decision. Keep the two hybrids out of
// training. Rotate within rounds and reverse the initial order on replay.
async function compareAssociations(shaders, reverse=false, repeats=30) {
    const names = ['b65536','l65536','r65536','zig65536','zag65536']
    if (shaders.fit65536) names.push('fit65536')
    if (shaders.trained65536) names.push("trained65536")
    if (reverse) names.reverse()
    const programs = Object.fromEntries(names.map(name=>{
        if (!shaders[name]) throw Error('missing '+name)
        return [name+'@s22222222',shaders[name]]
    }))
    const result = await check(programs,65536,repeats,false,true)
    return {...result, reverse}
}

// Train on eight structural shapes with independent inner associations.
// Neither the bush nor the previously measured choices enter calibration.
async function compareBlocks(shaders, reverse=false) {
    const names = Array.from({length:8}, (_,i)=>'block'+i)
    if (reverse) names.reverse()
    const programs = Object.fromEntries(names.map(name=>{
        if (!shaders[name]) throw Error('missing '+name)
        return [name+'@s22222222',shaders[name]]
    }))
    return {...await check(programs,65536,24,false,true), reverse}
}

// Fixed covers isolate association, while each entry uses its own masks
// for the cooperative passes. The caller can also mix covers and readers.
async function compareJoint(entries, repeats=12, reverse=false) {
    const shaders={}, byName={}
    for(const {label,kernel,tile,cover,visible} of reverse?[...entries].reverse():entries) {
        if(!kernel || !tile?.includes('@workgroup_size(256)') || label.includes('@') ||
            !/^[127]+$/.test(cover) || (visible && !cover.startsWith('1')))
            throw Error('invalid joint entry '+label)
        const name='cached4@s'+cover+'@'+label+(visible?'@exposed':'')
        if(name in shaders) throw Error('duplicate joint entry')
        shaders[name]=kernel
        byName[name]=tile
    }
    const result=await check(shaders,65536,repeats,false,true,null,{byName})
    return {...result,reverse}
}

async function calibrateJoint(shaders, cover, reverse=false) {
    return compareJoint(Array.from({length:8},(_,i)=>({
        label:'block'+i,kernel:shaders['block'+i],tile:shaders['tile'+i],cover,
        visible:cover.startsWith('1')
    })),12,reverse)
}

// The joint entry returns its own packed schedule during table setup.
// Cross the two shapes with the old and new schedules, checking the
// independent reference on all four combinations. The explicit cover
// is a control supplied by joint_report.py, never used by the winner.
async function validateJoint(shaders, visible, control, reverse=false) {
    const bush = [shaders.b65536, shaders.cached4]
    const selected = visible ? [shaders.joint_visible, shaders.visible_round]
        : [shaders.joint_private, shaders.private_round]
    const original = visible ? 'exposed' : 'measured'
    const entries = [['baseline',bush,original],['cover',bush,'s'+control],
                     ['shape',selected,original],['both',selected,'joint']]
    return comparePolicies(entries,visible,control,reverse)
}

// Hold the cover fixed so only the choice of association changes.
async function validateActive(shaders, visible, control, reverse=false) {
    const entries = [
        ['baseline',[shaders.b65536,shaders.cached4],visible?'exposed':'measured'],
        ['scalar',visible?[shaders.joint_visible,shaders.visible_round]:
                          [shaders.joint_private,shaders.private_round],'joint'],
        ['active',visible?[shaders.active_visible,shaders.active_visible_round]:
                          [shaders.active_private,shaders.active_private_round],'joint']
    ]
    return comparePolicies(entries,visible,control,reverse)
}

async function comparePolicies(entries,visible,control,reverse) {
    const programs={}, byName={}
    for(const [label,[kernel,tile],mode] of reverse?entries.reverse():entries) {
        if(!kernel || !tile?.includes('@workgroup_size(256)')) throw Error(label)
        const name='cached4@'+mode+'@'+label+(visible?'@exposed':'')
        programs[name]=kernel
        byName[name]=tile
    }
    const result=await check(programs,65536,36,false,true,null,{byName})
    for(const [key,setup] of Object.entries(result.setup)){
        if(key.startsWith('cached4@joint@') && setup.steps.join('')!==control)
            throw Error('schedule mismatch for '+key)
    }
    return {...result,reverse,visible}
}
