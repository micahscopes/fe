"""Source-level field operations for the 4M forward BabyBear NN benchmark.

Input: generated shader directory. CUDA model follows upstream sppark
08033103c14f, ntt/ntt.cuh CT_NTT, ct_mixed_radix_narrow.cu and
parameters.cuh. Excludes root table setup, conversions and index math.
Counts logical products, before compiler folding and warp divergence.
"""
from pathlib import Path
import re
import sys

n = 1 << 22
half = n // 2
wgsl = Path(sys.argv[1])
masks = []
for start in (0, 9):
    source = (wgsl / f'placed-4-{start}.wgsl').read_text()
    raw = re.search(r'cached_region\(array<u32, 22>\((.*?)\)', source)[1]
    values = list(map(int, re.findall(r'(\d+)u', raw)))
    assert len(values) == 22 and (not masks or masks == values)
    masks = values

for start, width in [(7, 2), (16, 2), (18, 4)]:
    source = (wgsl / f'pass{start:02}.wgsl').read_text()
    assert f'r6, {start}u, {1 << width}u, global_x()' in source
    layers = re.findall(r'Layer\((\d+)u, (\d+)u, (\d+)u, (\d+)u\)', source)
    assert len(layers) == 22
    for d, row in enumerate(layers):
        prefix, suffix, before, after = map(int, row)
        assert prefix == 1 << d and prefix * suffix == n
        assert masks[d] == (prefix - before) | ((suffix - after) << d)

# A phase is nonzero exactly when both disjoint masked fields are nonzero.
# The final specialized layer multiplies just one quarter of the inputs.
products = []
for d, mask in enumerate(masks):
    lo = 1 << (mask & ((1 << d) - 1)).bit_count()
    hi = 1 << (mask >> d).bit_count()
    products.append(n // (lo * hi) * (lo - 1) * (hi - 1))
assert products[-1] == n // 4
print('butterflies', 22 * half)
for start, width in [(0, 7), (7, 2), (9, 7), (16, 2), (18, 4)]:
    print('Fe', start, width, sum(products[start:start + width]))
print('Fe data products', sum(products))

# The narrow CUDA kernel handles eight pairs per thread. Each pass
# starts with a plain butterfly. Later passes pre-scale both inputs.
data = 19 * half + 2 * n
updates = 2 * (n // 8) * 7
assembly = 0
for stage, width in [(7, 7), (14, 8)]:
    bits = 27 - stage
    diff = (1 << (width - 1)) - 1
    for tid in range(half // 8):
        tiz = (tid & ~diff) * 8 + (tid & diff)
        pos = (tiz >> (width - 1)) & ((1 << stage) - 1)
        rev = int(f'{(tiz & diff)*2:0{bits}b}'[::-1], 2)
        a = rev * pos
        b = a + (pos << (bits - 1))
        for shift in (24, 18, 12, 6):
            if not ((a | b) & ((1 << shift) - 1)):
                break
            assembly += 2
print('CUDA data products', data, 'root updates', updates, 'root assembly', assembly)
print('CUDA total products', data + updates + assembly)
