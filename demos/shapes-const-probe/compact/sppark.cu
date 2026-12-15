// Upstream and RISC Zero sppark, unmodified BabyBear kernels. Canonical input is valid
// because every butterfly is linear and its twiddle is in Montgomery form.
#include <chrono>
#include <cstdio>
#include <vector>
#include <ff/baby_bear.hpp>
#include <ntt/ntt.cuh>
#include <util/all_gpus.cpp>

int main() {
    static_assert(sizeof(fr_t) == 4);
    using clock_type = std::chrono::steady_clock;
    const auto& gpu = select_gpu();
    cudaStream_t stream = gpu;
    cudaDeviceProp props;
    CUDA_OK(cudaGetDeviceProperties(&props, gpu.cid()));
    fprintf(stderr, "%s CUDA %d\n", props.name, CUDART_VERSION);
    cudaEvent_t begin, end;
    CUDA_OK(cudaEventCreate(&begin));
    CUDA_OK(cudaEventCreate(&end));
    for (int depth : {16, 18, 20, 22}) {
        const unsigned n = 1u << depth;
        const size_t bytes = n * sizeof(fr_t);
        constexpr uint64_t p = 2013265921;
        uint64_t root = 1, base = 31;
        for (auto e = (p-1)/n; e; e >>= 1, base=base*base%p)
            if (e&1) root=root*base%p;
        fr_t* data;
        CUDA_OK(cudaMalloc(&data, bytes));
        std::vector<uint32_t> input(n, 1), output(n);
        for (int round = 0; round <= 10; ++round) {
            input[1] = round == 0 ? 2 : 1;
            auto start = clock_type::now();
            CUDA_OK(cudaMemcpyAsync(data,input.data(),bytes,cudaMemcpyHostToDevice,stream));
            CUDA_OK(cudaEventRecord(begin,stream));
            NTT::Base_dev_ptr(gpu,data,depth,NTT::InputOutputOrder::NN,
                              NTT::Direction::forward,NTT::Type::standard);
            CUDA_OK(cudaEventRecord(end,stream));
            CUDA_OK(cudaMemcpyAsync(output.data(),data,bytes,cudaMemcpyDeviceToHost,stream));
            CUDA_OK(cudaStreamSynchronize(stream));
            double host = std::chrono::duration<double,std::milli>(clock_type::now()-start).count();
            float ms;
            CUDA_OK(cudaEventElapsedTime(&ms,begin,end));
            uint64_t w = round == 0 ? 1 : 0;
            for (unsigned k = 0; k < n; ++k) {
                const unsigned expected = w + (k == 0 ? n : 0);
                if (output[k] != expected) {
                    fprintf(stderr,"n=%u round=%d k=%u got %u expected %u\n",n,round,k,output[k],expected);
                    return 2;
                }
                w=w*root%p;
            }
            printf("%u NN %d %.6f %.6f\n",n,round,ms,host);
        }
        CUDA_OK(cudaFree(data));
    }
    CUDA_OK(cudaEventDestroy(begin));
    CUDA_OK(cudaEventDestroy(end));
}
