#include <stdint.h>
#include <stdio.h>
#include <time.h>
extern uint64_t via_limbs(uint32_t, uint32_t);
extern uint64_t via_widen(uint32_t, uint32_t);
static uint64_t ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}
static int check(uint32_t x, uint32_t y) {
    uint64_t want = (uint64_t)x * y;
    return via_limbs(x,y) == want && via_widen(x,y) == want;
}
int main(void) {
    const uint32_t xs[] = {0,1,65535,65536,2013265921,0x80000000,UINT32_MAX};
    for (unsigned i=0; i<7; i++)
        for (unsigned j=0; j<7; j++)
            if (!check(xs[i],xs[j])) return 1;
    uint32_t x = 37;
    for (unsigned i=0; i<100000; i++) {
        x = x*1664525u + 1013904223u;
        if (!check(x, i*2654435761u)) return 1;
    }
    puts("verified 100049 pairs");
    for (unsigned round=0; round<12; round++) {
        uint64_t sums[2] = {0};
        for (unsigned j=0; j<2; j++) {
            unsigned k = j ^ (round & 1);
            uint64_t (*fn)(uint32_t,uint32_t) = k ? via_limbs : via_widen;
            uint64_t start = ns(), sum = 0;
            for (unsigned i=0; i<4000000; i++)
                sum += fn(i*2654435761u, i*1664525u+1013904223u);
            uint64_t dt = ns()-start;
            printf("%u %s %llu %llu\n", round, k?"limbs":"widen",
                   (unsigned long long)dt, (unsigned long long)sum);
            sums[k] = sum;
        }
        if (sums[0] != sums[1]) return 1;
    }
}
