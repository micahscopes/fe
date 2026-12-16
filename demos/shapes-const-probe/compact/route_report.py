"""Compare complete 4M paths. Reject missing controls, checks or samples."""
from collections import defaultdict
from pathlib import Path
from statistics import median
import sys

def resident_samples(base, err, rows):
    for marker in ('mixed22 Fe product mask 5', 'mixed22 CTFE [7, 2, 7, 2, 4]',
                   'mixed22 7 dense verified 4194304'):
        assert marker in err, (base, marker)
    assert rows[0] == 'NVIDIA GeForce RTX 5090'
    return [row.split() for row in rows if row.startswith('mixed22 7 ')]


root = Path(sys.argv[1])
series_list = [('stripe', ''), ('rounds', 'unroll'), ('sharedrounds', ''), ('routehold', '')]
if sys.argv[2:]:
    assert sys.argv[2:] in (['fresh'], ['rem'], ['ownership'], ['late'], ['pages'])
    series_list = [(sys.argv[2], '')]
for series, prefix in series_list:
    modes = ['rankgpu'] + [prefix + name for name in ('direct4','stripe4','direct8','stripe8')]
    if series == 'sharedrounds':
        modes = ['rankgpu', 'unrollshared', 'unrolldirect4']
    if series == 'routehold':
        modes = ['cuda', 'unrolldirect8', 'rankgpu']
    if series == 'fresh':
        modes = ['shared', 'direct8', 'direct4', 'stripe8']
    if series == 'ownership':
        modes = ['recurrence8', 'basis8']
    if series == 'late':
        modes = ['basis8', 'hoist-basis8']
    if series == 'pages':
        modes = ['fe-one-page', 'fe-two-pages']
    if series == 'rem':
        modes = ['base', 'subtract', 'baseFast', 'subtractFast']
    fingerprints = set()
    runs = defaultdict(list)
    for i, mode in enumerate(modes + modes[::-1], 1):
        base = root / f'{series}-{i}-{mode}'
        err = base.with_suffix('.err').read_text()
        rows = base.with_suffix('.log').read_text().splitlines()
        if series in ('fresh', 'rem', 'ownership', 'late'):
            assert err.count('cooperative=true extended=true') == 2
            assert err.count('validated fe ') == 6
            assert 'mixed22 2 dense verified 4194304' in err
            assert ('checked placed-4-0' in err) == (mode in ('shared', 'base', 'subtract'))
        if series == 'pages':
            form, size = (('unrolled', 2064) if mode == 'fe-one-page'
                          else ('alternating', 4128))
            assert err.count('cooperative=true extended=true') == 2
            assert err.count(f'validated {mode} ') == 6
            assert 'mixed22 2 dense verified 4194304' in err
            for start in (0, 9):
                marker = f'checked {form}-4-{start} groups=8192 threads=256 shared={size}'
                assert marker in err.splitlines(), (base, marker)
            hashes = tuple(line.split()[-1] for line in err.splitlines()
                           if line.startswith('module fnv1a '))
            assert len(hashes) == 6
            fingerprints.add(hashes)
        if series == 'late':
            hashes = tuple(line.split()[-1] for line in err.splitlines()
                           if line.startswith('module fnv1a '))
            assert len(hashes) == 6
            fingerprints.add(hashes)
        if mode == 'cuda':
            assert 'NVIDIA GeForce RTX 5090 CUDA' in err
            timed = [row.split() for row in rows if row.startswith('4194304 NN ')]
        else:
            timed = resident_samples(base, err, rows)
        assert [int(row[2]) for row in timed] == list(range(11))
        runs[mode].extend((float(row[3])*1000, float(row[4])) for row in timed[1:])
    if series == 'late':
        assert len(fingerprints) == 1, 'SPIR-V modules changed across replays'
    if series == 'pages':
        assert len(fingerprints) == 2
        left, right = fingerprints
        assert [i for i in range(6) if left[i] != right[i]] == [1, 3]
    print(series, 'GPU us, host ms, GPU us by block')
    for mode, samples in runs.items():
        gpu, host = zip(*samples)
        print(mode, *(round(median(xs), 4) for xs in (gpu, host, gpu[:10], gpu[10:])))
