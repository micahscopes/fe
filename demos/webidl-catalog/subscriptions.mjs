// Install a complete Fe listener plan or unwind its successful prefix.
// The dispatch function is scoped to this registration, including when a
// browser callback was already queued before removal. Capture is false.
export function subscribeEvents(add,remove,plan,targets,names,options,dispatch){
    const seen=new Set(),installed=[]
    let active=false
    if(!plan.length||plan.length%3)throw Error('Incomplete listener plan')
    for(let i=0;i<plan.length;i+=3){
        const [slot,kind,handler]=plan.slice(i,i+3)
        const key=slot+':'+kind
        if(!targets[slot]||!names[kind]||seen.has(key)||
           ![slot,kind,handler].every(x=>Number.isSafeInteger(x)&&x>=0))
            throw Error('Invalid listener plan')
        seen.add(key)
    }
    function close(){
        active=false
        while(installed.length)remove(...installed.pop())
    }
    try{
        for(let i=0;i<plan.length;i+=3){
            const [slot,kind,handler]=plan.slice(i,i+3)
            const name=names[kind],target=targets[slot]
            const callback=event=>{if(active)dispatch(handler,event,name)}
            add(target,name,callback,options[name])
            installed.push([target,name,callback])
        }
        active=true
    }catch(error){close();throw error}
    return close
}
