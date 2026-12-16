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
    const targets=[form,input,select,article]
    const names=['change','submit','click','keydown']
    const keys=['','ArrowLeft','ArrowRight','Home','End']
    const seen=new Set()
    const {listeners,route,open}=receipt
    if(listeners.length!==15)throw Error('Missing event bindings.')
    for(let i=0;i<listeners.length;i+=3){
        const [target,kind,handler]=listeners.slice(i,i+3)
        if(!targets[target]||!names[kind]||handler>=5||seen.has(handler))
            throw Error('Invalid event binding.')
        seen.add(handler)
        targets[target].addEventListener(names[kind],event=>{
            if(form.hidden)return
            const button=event.target.closest('button[data-event]')
            const code=button?Number(button.dataset.event):0xffffffff
            const key=event.altKey||event.metaKey||event.ctrlKey?0:Math.max(0,keys.indexOf(event.key))
            const x=input.valueAsNumber
            const value=input.validity.valid&&Number.isInteger(x)?x:0xffffffff
            const action=route(handler,code,key,value)>>>0
            if(action&1024)event.preventDefault()
            if((action&255)===255)return
            render(action&255,value)
            if(action&768){
                const inspect=!!(action&512)
                const focus=article.querySelector(inspect?'.pairs [aria-pressed=true]':'nav [aria-current]')
                focus?.focus({preventScroll:!inspect})
            }
        })
    }
    form.hidden=false
    render(open)
}
startPreview().catch(fail)
