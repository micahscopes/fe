// Upstream and RISC Zero sppark, unmodified BabyBear kernels. Canonical input is valid
// because every butterfly is linear and its twiddle is in Montgomery form.
#include <chrono>
#include <cstdio>
#include <vector>
#include <string>
#include <fstream>
#ifndef BABY_BEAR_CANONICAL
#error "The Fe comparison uses roots derived from 31. Define BABY_BEAR_CANONICAL."
#endif
#include <ff/baby_bear.hpp>
#include <ntt/ntt.cuh>
#include <util/all_gpus.cpp>

int main(int argc, char** argv) {
    if (argc > 2) return 1;
    const bool varied = argc == 2;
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
        if (varied && depth != 16) continue;
        const unsigned n = 1u << depth;
        const size_t bytes = n * sizeof(fr_t);
        constexpr uint64_t p = 2013265921;
        uint64_t root = 1, base = 31;
        for (auto e = (p-1)/n; e; e >>= 1, base=base*base%p)
            if (e&1) root=root*base%p;
        fr_t* data;
        CUDA_OK(cudaMalloc(&data, bytes));
        std::vector<uint32_t> input(n, 1), output(n);
        // Optional paired run consumes the identical Montgomery vectors
        // and natural-order final cuts as the Vulkan replay.
        std::vector<std::vector<uint32_t>> vectors(3), spectra(3);
        if (varied) {
            auto read = [&](std::vector<uint32_t>& row, const char* file, int i, int offset) {
                row.resize(n);
                std::ifstream f(std::string(argv[1]) + "/" + file + std::to_string(i), std::ios::binary);
                return bool(f.seekg(offset*bytes).read(reinterpret_cast<char*>(row.data()), bytes));
            };
            for (int i = 0; i < 3; ++i)
                if (!read(vectors[i], "input", i, 0) || !read(spectra[i], "cuts", i, 15)) return 3;
        }
        for (int round = varied ? -2 : 0; round <= (varied ? 21 : 10); ++round) {
            const int index = (round+2)%3;
            if (varied) input = vectors[index];
            else input[1] = round == 0 ? 2 : 1;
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
                const unsigned expected = varied ? spectra[index][k] : w + (k == 0 ? n : 0);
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
