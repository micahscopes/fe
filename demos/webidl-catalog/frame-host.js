// Generated from Window via webidl-catalog/frame-provider.mjs.
function frameProvider(scope){
    return {
        request:callback=>scope.requestAnimationFrame(callback),
        cancel:handle=>scope.cancelAnimationFrame(handle),
    }
}
