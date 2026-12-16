#include <stdint.h>
#include <stdio.h>

extern uint64_t pair_words(uint32_t, uint32_t, uint32_t, uint32_t);
static const uint64_t p = 2013265921;
static uint64_t scale(uint64_t x, uint64_t w) {
    // R^-1 mod p for R = 2^32
    return (x * w % p) * 943718400 % p;
}
static int check(uint32_t x, uint32_t y, uint32_t a, uint32_t b) {
    uint64_t l = scale(x, a), r = scale(y, b);
    uint64_t expected = (l + r) % p | (((l + p - r) % p) << 32);
    if (pair_words(x, y, a, b) == expected) return 0;
    fprintf(stderr, "Mismatch for %u %u %u %u\n", x, y, a, b);
    return 1;
}
int main(void) {
    uint32_t edge[] = {0, 1, 268435454, p-1, p, p+1, 2*p, UINT32_MAX};
    for (unsigned i = 0; i < 4096; i++)
        if (check(edge[i&7], edge[i>>3&7], edge[i>>6&7], edge[i>>9])) return 1;
    uint32_t seed = 17, v[4];
    for (unsigned i = 0; i < 100000; i++) {
        for (unsigned j = 0; j < 4; j++) {
            seed = seed * 1664525u + 1013904223u;
            v[j] = seed;
        }
        if (check(v[0], v[1], v[2], v[3])) return 1;
    }
    puts("104096 weighted pairs passed");
}
