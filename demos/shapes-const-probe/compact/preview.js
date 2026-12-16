// The differential test harness switches this on before loading its frame.
const verifyAll=false
const [listen,cancel,focus,remove]=browser
let unsubscribe,closed=false
const select=document.querySelector('#profile'), input=document.querySelector('#index')
const article=document.querySelector('article'), statusLine=document.querySelector('#status')
const form=document.querySelector('form')
function fail(error) {
    closed=true
    unsubscribe?.()
    article.replaceChildren()
    form.hidden=true
    statusLine.textContent='Unable to verify this run. '+error.message
}
async function startPreview() {
    if(!navigator.gpu) throw Error('Open in a secure browser with WebGPU.')
    const receipt=await runProfiles(assets,select.options,verifyAll?undefined:{name:select.value})
    if(closed)return
    const {menu}=receipt
    for(const [name,record] of Object.entries(receipt.setup)){
        if(menu(0,name,record).action!==1)throw Error('Invalid initial receipt.')
    }
    let cursor=0,view=receipt.setup[select.value],requestedEvent
    function apply(next,error){
        if(closed)return
        switch(next.action){
        case 1:return
        case 2:
            queueMicrotask(()=>{
                if(!closed)try{apply(menu(2))}catch(e){fail(e)}
            })
            return
        case 3:
            if(verifyAll)throw Error('Missing profile.')
            runProfiles({...assets,product:null},select.options,next).then(run=>{
                if(closed)return
                const record=run.setup[next.name]
                if(!record)throw Error('Missing verified run.')
                apply(menu(3,next.name,record,next.ticket))
            },e=>{
                if(!closed)apply(menu(4,next.name,null,next.ticket),e)
            }).catch(fail)
            return
        case 4:
            if(next.name!==select.value)throw Error('Stale view.')
            view=next
            input.disabled=false
            render(requestedEvent)
            return
        case 5:throw error??Error('Verification failed.')
        }
    }
    function request(reply){
        requestedEvent=reply.event
        const next=reply.profile===undefined?menu(1,select.value):menu(5,reply.profile,reply)
        if(next.action!==4){
            view=null
            input.disabled=true
            article.replaceChildren()
            statusLine.textContent='Verifying '+select.selectedOptions[0].textContent+'…'
        }
        apply(next)
    }
    function render(event,value=0) {
        try {
            const frame=receipt.draw(view.command,view.schedule,cursor,event,value)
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
                request(reply)
                return
            }
            if(!view)return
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
