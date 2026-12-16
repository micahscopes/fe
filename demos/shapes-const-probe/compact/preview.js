const [listen,cancel,focus,remove]=browser
let unsubscribe,closed=false
const select=document.querySelector('#profile'), input=document.querySelector('#index')
const article=document.querySelector('article'), statusLine=document.querySelector('#status')
const form=document.querySelector('form')
function fail(error) {
    unsubscribe?.()
    article.replaceChildren()
    form.hidden=true
    statusLine.textContent='Unable to verify this run. '+error.message
}
async function startPreview() {
    if(!navigator.gpu) throw Error('Open in a secure browser with WebGPU.')
    const receipt=await runProfiles(assets,select.options)
    if(closed)return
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
    const {listeners,respond,open}=receipt
    if(listeners.length!==18)throw Error('Missing event bindings.')
    for(let i=0;i<listeners.length;i+=3){
        const [target,kind,handler]=listeners.slice(i,i+3)
        if(!targets[target]||!names[kind]||handler>=6||seen.has(handler))
            throw Error('Invalid event binding.')
        seen.add(handler)
    }
    unsubscribe=subscribeEvents(listen,remove,listeners,targets,names,{},(handler,event)=>{
        if(form.hidden)return
        const button=event.target.closest('button[data-event]')
        const code=button?Number(button.dataset.event):0xffffffff
        const key=event.altKey||event.metaKey||event.ctrlKey?0:Math.max(0,keys.indexOf(event.key))
        const x=input.valueAsNumber
        const value=input.validity.valid&&Number.isInteger(x)?x:0xffffffff
        try {
            const reply=respond(handler,code,key,value)
            if(reply.cancel)cancel(event)
            if(reply.event===undefined)return
            if(reply.profile!==undefined)select.value=reply.profile
            if(reply.profile!==undefined||event.target===select){
                for(const node of form.querySelectorAll('fieldset button'))
                    node.setAttribute('aria-pressed',String(node===button))
            }
            render(reply.event,value)
            if(reply.focus!==undefined&&!form.hidden){
                const selectors=['nav [aria-current]','.pairs [aria-pressed=true]']
                const node=article.querySelector(selectors[reply.focus])
                if(node)focus(node,{preventScroll:reply.preventScroll})
            }
        } catch(error) { fail(error) }
    })
    if(assets.product)document.querySelector('#product').hidden=false
    form.hidden=false
    render(open)
}
addEventListener('pagehide',event=>{
    if(!event.persisted){
        closed=true
        unsubscribe?.()
    }
})
startPreview().catch(fail)
