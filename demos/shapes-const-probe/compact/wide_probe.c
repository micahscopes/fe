// Load the cubin assembled from wide.ll without a CUDA runtime dependency.
#include <cuda.h>
#include <stdint.h>
#include <stdio.h>
#include <dlfcn.h>
#define LOAD(f) __typeof__(&f) call_##f = dlsym(lib, #f); if (!call_##f) { puts(#f); return 2; }
#define CHECK(f, ...) do { CUresult e = call_##f(__VA_ARGS__); if (e) { fprintf(stderr, #f " failed %d\n", e); return 1; } } while (0)
int main(int argc, char **argv) {
    if (argc != 2) return 2;
    void *lib = dlopen("libcuda.so.1", RTLD_NOW);
    if (!lib) { puts(dlerror()); return 2; }
    LOAD(cuInit)
    LOAD(cuDeviceGet)
    LOAD(cuDeviceGetName)
    LOAD(cuDevicePrimaryCtxRetain)
    LOAD(cuCtxSetCurrent)
    LOAD(cuModuleLoad)
    LOAD(cuModuleGetFunction)
    LOAD(cuMemAlloc_v2)
    LOAD(cuLaunchKernel)
    LOAD(cuMemcpyDtoH_v2)
    LOAD(cuMemFree_v2)
    LOAD(cuModuleUnload)
    LOAD(cuDevicePrimaryCtxRelease_v2)
    CUdevice dev;
    CUcontext ctx;
    CUmodule module;
    CUfunction kernel;
    CUdeviceptr dst;
    char name[256];
    uint64_t output[1024];
    CHECK(cuInit, 0);
    CHECK(cuDeviceGet, &dev, 0);
    CHECK(cuDeviceGetName, name, sizeof name, dev);
    CHECK(cuDevicePrimaryCtxRetain, &ctx, dev);
    CHECK(cuCtxSetCurrent, ctx);
    CHECK(cuModuleLoad, &module, argv[1]);
    CHECK(cuModuleGetFunction, &kernel, module, "wide");
    CHECK(cuMemAlloc_v2, &dst, sizeof output);
    uint32_t cases[] = {0xffffffffu, 0, 1, 65535, 65536, 2013265921, 0x80000000};
    for (unsigned i = 0; i < sizeof cases / sizeof *cases; i++) {
        void *args[] = {&dst, &cases[i]};
        CHECK(cuLaunchKernel, kernel, 1,1,1, 1024,1,1, 0, NULL, args, NULL);
        CHECK(cuMemcpyDtoH_v2, output, dst, sizeof output);
        for (unsigned j = 0; j < 1024; j++)
            if (output[j] != (uint64_t)j * cases[i]) {
                fprintf(stderr, "mismatch case %u lane %u\n", i, j);
                return 1;
            }
    }
    CHECK(cuMemFree_v2, dst);
    CHECK(cuModuleUnload, module);
    CHECK(cuDevicePrimaryCtxRelease_v2, dev);
    printf("%s verified %zu products\n", name, sizeof cases / sizeof *cases * 1024);
}
