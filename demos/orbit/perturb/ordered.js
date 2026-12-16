// A job has an independent first stage and an ordered continuation.
// The first stage owns all resources until its promise settles. At most
// one successor can be in flight, even across cancellation.
async function* orderedJobs(request,signal){
    let index=0,pending
    function launch(){
        if(signal.aborted)return
        const job=request(index++)
        if(!job)return
        // Capture failures immediately, including a failure in the
        // successor while the current continuation is still running.
        return job.start().then(finish=>({job,finish}),error=>({error}))
    }
    try{
        pending=launch()
        while(pending){
            const entry=await pending
            pending=undefined
            if(signal.aborted)return
            if('error' in entry)throw entry.error
            const {job,finish}=entry
            if(job.overlap)pending=launch()
            const value=await finish()
            if(signal.aborted)return
            yield {job,value}
            if(!job.overlap)pending=launch()
        }
    }finally{
        if(pending)await pending
    }
}
