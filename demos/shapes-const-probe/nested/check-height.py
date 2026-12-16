"""Replay emitted scan tables. Usage: python3 check-height.py WGSL_DIR [RUN.json ...]"""

from collections import Counter
from functools import cache
from hashlib import sha256
import json
from pathlib import Path
import re
from statistics import median
import sys


@cache
def histogram(n):
    """Count every ordered binary tree, retaining even dominated ones."""
    if n == 1:
        return Counter({(0, 0): 1})
    counts = Counter()
    for k in range(1, n):
        for (lh, lw), left in histogram(k).items():
            for (rh, rw), right in histogram(n - k).items():
                counts[max(lh, rh) + 1, lw + rw + n - k] += left * right
    return counts


def replay(words, height, sparse):
    assert len(words) == 16 * (height + 1)
    values = [(i,) for i in range(16)]
    copies = [False] * 16
    joins = {}
    for d in range(height + 1):
        row = words[16*d:16*d+16]
        slots = [part for value in values for part in (value, ())]
        pairs = []
        for i, word in enumerate(row):
            assert word >> 16 == int(sparse and copies[i])
            a, b = word & 255, (word >> 8) & 255
            assert a < 32 and b < 32
            pairs.append((slots[a], slots[b]))
        if d == height:
            for i, (prefix, total) in enumerate(pairs):
                assert prefix == tuple(range(i)) and total == tuple(range(16))
            break
        copies = [not left for _, left in pairs]
        values = []
        for i, (right, left) in enumerate(pairs):
            assert right and right[-1] == i
            if left:
                assert left[-1] + 1 == right[0]
                assert (left[-1], i) not in joins
                joins[left[-1], i] = d
            values.append(left + right)

    # Recover a nested tree from observed broadcasts. A subtree's final
    # join is the last write to its rightmost output.
    def recover(lo, hi):
        if hi - lo == 1:
            return 0
        depth, cut = max((d, k + 1) for (k, i), d in joins.items()
                         if i == hi - 1 and lo <= k < i)
        for i in range(cut, hi):
            assert joins.pop((cut - 1, i)) == depth
        assert max(recover(lo, cut), recover(cut, hi)) == depth
        return depth + 1

    work = len(joins)
    assert recover(0, 16) == height and not joins
    return work


def main(directory, *runs):
    counts = histogram(16)
    assert sum(counts.values()) == 9694845
    digests = {}
    for h, label in enumerate(('four', 'five', 'six'), 4):
        optimum = min(w for d, w in counts if d <= h)
        for sparse in (False, True):
            name = label + '_sparse' if sparse else ('fixed' if h == 4 else label) + '_round'
            shader = (Path(directory) / (name + '.wgsl')).read_bytes()
            digests[name] = sha256(shader).hexdigest()
            pattern = rf'array<u32, {16*(h+1)}>\(([^)]*)\)'
            table, = set(re.findall(pattern, shader.decode()))
            words = [int(w.strip().removesuffix('u')) for w in table.split(',')]
            assert replay(words, h, sparse) == optimum
        print(h, 'rounds,', optimum, 'joins,', counts[h, optimum], 'optimal trees at this height')
    samples = []
    for path in runs:
        run = json.loads(Path(path).read_text())
        assert dict(run['shaders']) == digests
        assert run['groups'] == 1024
        assert Counter(r[1] for r in run['samples']) == {key: 12 for key in digests}
        samples.extend(run['samples'])
    if samples:
        for name in digests:
            rows = [r for r in samples if r[1] == name]
            print(name, len(rows), 'samples,', median(r[2] for r in rows)/1000,
                  'us GPU,', round(median(r[3] for r in rows), 3), 'ms wall')


if __name__ == '__main__':
    if not __debug__:
        raise RuntimeError('Enable Python assertions')
    main(*sys.argv[1:])
