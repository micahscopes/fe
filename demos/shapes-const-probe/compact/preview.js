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
    let cursor=0
    function render(event,value=0) {
        try {
            const {command,schedule}=receipt.setup[select.value]
            const frame=receipt.draw(command,schedule,cursor,event,value)
            const expanded=article.querySelector('details')?.open
            article.innerHTML=frame.html
            if(expanded)article.querySelector('details').open=true
            input.value=frame.index
            statusLine.textContent=frame.status
            cursor=frame.next
        } catch(error) { fail(error) }
    }
    function edit(){
        if(input.checkValidity()&&Number.isInteger(input.valueAsNumber))render(Number(input.dataset.event),input.valueAsNumber)
    }
    input.addEventListener('change',edit)
    form.addEventListener('submit',event=>{event.preventDefault();edit()})
    select.addEventListener('change',()=>render(Number(select.dataset.event)))
    article.addEventListener('click',event=>{
        const button=event.target.closest('button[data-event]')
        if(!button)return
        render(Number(button.dataset.event))
        const inspect=button.closest('.pairs')||button.matches('.inspect')
        const target=article.querySelector(inspect?'.pairs [aria-pressed=true]':'nav [aria-current]')
        target?.focus({preventScroll:!inspect})
    })
    form.hidden=false
    render(Number(form.dataset.open))
}
startPreview().catch(fail)
