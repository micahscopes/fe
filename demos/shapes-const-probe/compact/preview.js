const select=document.querySelector('#profile'), input=document.querySelector('#index')
const article=document.querySelector('article'), statusLine=document.querySelector('#status')
const form=document.querySelector('form')
function fail(error) {
    article.replaceChildren()
    form.hidden=true
    statusLine.textContent='Unable to verify this run. '+error.message
}
async function startPreview() {
    if(!navigator.gpu) throw Error('Open in a secure browser with WebGPU.')
    const receipt=await runProfiles(assets,select.options)
    let depth=8
    function render(next=depth,index=input.valueAsNumber) {
        if(!input.checkValidity()||!Number.isInteger(index)) return
        try {
            const {command,schedule,steps}=receipt.setup[select.value]
            article.innerHTML=receipt.draw(command,schedule,next,index)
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
