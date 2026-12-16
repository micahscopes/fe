"""Audit two resident sweep22 runs. Durations in the files are milliseconds."""
from collections import defaultdict
from itertools import product
from pathlib import Path
from statistics import median
import sys

root = Path(sys.argv[1])
expected = {''.join(map(str, path)) for n in range(1, 6)
            for path in product((1, 2, 4, 7), repeat=n) if sum(path) == 22}
expected.update('4'*i + '2' + '4'*(5-i) for i in range(6))
assert len(expected) == 46


def read(name):
    lines = (root / (name + '.log')).read_text().splitlines()
    err = (root / (name + '.err')).read_text().splitlines()
    assert any(line.startswith('mixed22 CTFE ') for line in err)
    checks = [s.split()[1] for s in err if s.endswith(' dense verified 4194304')]
    assert set(checks) == expected and len(checks) == len(expected)
    samples = defaultdict(list)
    for s in lines[1:]:
        entry, path, trial, gpu, host = s.split()
        assert entry == 'mixed22' and int(trial) == len(samples[path])
        assert 0 < float(gpu) <= float(host)
        samples[path].append((float(gpu)*1000, float(host)))
    assert list(samples) == checks and all(len(v) == 11 for v in samples.values())
    return lines[0], {p: v[1:] for p, v in samples.items()}


device, first = read('sweep22')
other, second = read('sweep22-reverse')
assert device == other and list(first) == list(reversed(second))
print(device)
print('widths forward_us reverse_us pooled_us host_ms')
def times(path):
    runs = first[path], second[path], first[path]+second[path]
    return [median(gpu for gpu, _ in run) for run in runs] + [median(host for _, host in runs[2])]


for path in sorted(expected, key=lambda p: times(p)[2]):
    print(path, *(f'{v:.3f}' for v in times(path)))

if '--holdout' in sys.argv:
    finalists = sorted(expected, key=lambda p: times(p)[2])[:3]
    all_samples = defaultdict(list)
    for i in range(1, 4):
        name = 'hold22-' + str(i)
        lines = (root / (name + '.log')).read_text().splitlines()
        assert lines[0] == device
        checks = [s.split()[1] for s in (root / (name + '.err')).read_text().splitlines()
                  if s.endswith(' dense verified 4194304')]
        assert sorted(checks) == sorted(finalists)
        assert len(lines) == 34
        for j, s in enumerate(lines[1:]):
            entry, path, trial, gpu, host = s.split()
            assert entry == 'mixed22' and path == checks[j//11] and int(trial) == j%11
            if int(trial):
                all_samples[path].append((float(gpu)*1000, float(host), j//11))
    print('holdout first_us second_us third_us pooled_us host_ms')
    for path in finalists:
        results = all_samples[path]
        assert all(sum(row[2] == k for row in results) == 10 for k in range(3))
        stats = [median(row[0] for row in results if row[2] == k) for k in range(3)]
        stats.extend(median(row[k] for row in results) for k in (0, 1))
        print(path, *(f'{v:.3f}' for v in stats))

# Export observations in lexical order, without ranking the Fe alternatives.
if '--fe' in sys.argv:
    print('const OBSERVED22: [[u32; 2]; 46] = [')
    for path in sorted(expected):
        packed = sum(int(x) << (3*i) for i, x in enumerate(path))
        print(f'    [{packed}, {round(1000*times(path)[2])}], // {path}')
    print(']')
