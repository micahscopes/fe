const select=document.querySelector('#profile'), input=document.querySelector('#index')
const article=document.querySelector('article'), statusLine=document.querySelector('#status')
const form=document.querySelector('form')
function fail(error) {
    article.replaceChildren()
    form.hidden=true
    statusLine.textContent='Unable to verify this run. '+error.message
}
async function startPreview() {
    if(!navigator.gpu) throw Error('Open in a secure browser with WebGPU and timestamp queries.')
    const bytes=Uint8Array.from(atob(assets.wasm),c=>c.charCodeAt(0))
    const programs=Object.fromEntries([...select.options].map(o=>[o.value,assets.base]))
    const receipt=await check(programs,65536,2,false,true,null,{cached:assets.cached})
    await checkGraph(bytes, receipt)
    let markup=''
    const {instance}=await WebAssembly.instantiate(bytes,{env:{
        __fe_revert(){throw Error('Fe rejected this frame.')},
        sys_wasm_log_u64(value){
            if(value>127n||value<0n||markup.length>=16384) throw Error('Invalid frame.')
            markup+=String.fromCharCode(Number(value))
        }
    }})
    let depth=8
    function render(next=depth,index=input.valueAsNumber) {
        if(!input.checkValidity()||!Number.isInteger(index)) return
        try {
            const {command,schedule,steps}=receipt.setup[select.value]
            markup=''
            if(instance.exports.draw_graph(command,schedule,next,index)!==0)
                throw Error('The graph and execution schedule disagree.')
            article.innerHTML=markup
            depth=next
            input.value=index
            statusLine.textContent=steps.join(' + ')+' layers · '+steps.length+' passes · 65,536 outputs verified on 3 inputs'
        } catch(error) { fail(error) }
    }
    input.addEventListener('change',()=>render())
    form.addEventListener('submit',event=>{event.preventDefault();render()})
    select.addEventListener('change',()=>render())
    article.addEventListener('click',event=>{
        const destination=event.target.closest('button[data-depth]')
        if(!destination) return
        if(!input.checkValidity()) input.value=destination.dataset.index
        render(Number(destination.dataset.depth),Number(destination.dataset.index))
        article.querySelector('[aria-current]')?.focus({preventScroll:true})
    })
    form.hidden=false
    render()
}
startPreview().catch(fail)
