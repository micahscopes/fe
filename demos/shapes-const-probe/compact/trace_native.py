"""Report 4M pass times and count identity factors from both emitted shaders."""
import re
import sys
from pathlib import Path
from statistics import median

directory = Path(sys.argv[1])
private = (directory / "mixed22.wgsl").read_text()
tile = (directory / "cached22.wgsl").read_text()
layers = re.findall(r"Layer\((\d+)u, (\d+)u, (\d+)u, (\d+)u\)", private)
packed = tile.split("cached_region(array<u32, 22>(", 1)[1].split(")", 1)[0]
masks = list(map(int, re.findall(r"(\d+)u", packed)))
assert len(layers) == len(masks) == 22
n = 1 << 22
ones = []
for d, layer in enumerate(layers):
    prefix, suffix, before, after = map(int, layer)
    assert prefix == 1 << d and suffix == n >> d
    low, high = prefix - before, suffix - after
    assert low >= 0 and high >= 0 and masks[d] == low | (high << d)
    # The product is below N. It vanishes iff either disjoint field is zero.
    a, b = low.bit_count(), high.bit_count()
    ones.append((n >> a) + (n >> b) - (n >> (a + b)))

samples = []
runs = []
for line in Path(sys.argv[2]).read_text().splitlines():
    row = line.split()
    if row[:2] == ["sample", "mixed22"]:
        samples.append(tuple(map(int, row[2:])))
    elif row[:1] == ["mixed22"]:
        if row[1] == "7" and int(row[2]) > 0:
            start = 0
            for number, layer, width, elapsed, gap in samples:
                assert number == int(row[2]) and layer == start
                start += width
            assert start == 22
            assert abs(sum(t + g for _, _, _, t, g in samples) - float(row[3])*1e6) < 10
            runs.append(samples)
        samples = []
assert len(runs) == 10 and len({len(r) for r in runs}) == 1
print("start width GPU_us preceding_gap_us identity_factors total_factors")
for column in zip(*runs):
    _, d, w, _, _ = column[0]
    assert all(r[1:3] == (d, w) for r in column)
    print(d, w, median(r[3] for r in column)/1000, median(r[4] for r in column)/1000,
          sum(ones[d:d+w]), n*w)
for label, indices in [("compute", [3]), ("gap", [4]), ("total", [3, 4])]:
    print(label, median(sum(r[i] for r in run for i in indices) for run in runs)/1000)
print("identity", sum(ones), "of", n*22)


def uniform_identities(mask, layer, varying):
    """Count words whose entire lane block has exponent zero."""
    low = mask & ((1 << layer) - 1)
    high = mask ^ low
    # The block visits every combination of the varying bits. If a
    # field varies, one assignment makes it nonzero. Disjoint fields
    # can attain both nonzero values together. Only fixed zero fields
    # can therefore justify skipping the product for the entire block.
    a = 0 if low & varying else n >> low.bit_count()
    b = 0 if high & varying else n >> high.bit_count()
    return a + b - (a * b // n)


# Model consecutive blocks of 32 logical lanes, separately for each
# butterfly operand. This mapping is not guaranteed by WebGPU.
for _, start, width, _, _ in runs[0]:
    if width != 7:
        continue
    counts = []
    for step in range(width):
        middle = (1 << step) - 1
        varying = ((31 & middle) << start) | ((31 & ~middle) << 15)
        d = start + step
        assert varying.bit_count() == 5 and varying < n // 2
        count = uniform_identities(masks[d], d, varying)
        assert 0 <= count <= ones[d] and count % 32 == 0
        counts.append(count)
    print("block32", start, counts, sum(counts), "of", n * width)
