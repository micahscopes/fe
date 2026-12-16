"""Validate the two browser captures against local shaders and summarize paired runs."""
from hashlib import sha256
import json
import re
from pathlib import Path
from statistics import median
import subprocess
import sys

NAMES = ['cached4@joint@active', 'radix4@1@manual', 'cached4@measured@bush',
         'radix4@1@canonical', 'radix4@1@scaled']


def report(directory, forward, reverse, *options):
    calibration = options == ('axes', 'calibration')
    if calibration:
        options = ('axes',)
    assert options in [(), ('grid',), ('sweep',), ('axes',)]
    entries = NAMES.copy()
    if options == ('grid',):
        entries.append('radix4@1@grid')
    if options == ('sweep',):
        entries.extend(f'radix4@1@tiles{t}' for t in [1, 2, 4])
    if options == ('axes',):
        entries.extend(f'radix4@1@axis{cut}' for cut in [6, 8, 10])
    emit = Path(__file__).with_name('time-radix4.mjs')
    hashes = json.loads(subprocess.check_output(['node', emit, directory, 'forward', 'hashes', *options]))
    assert hashes['radix4'] == sha256(emit.with_name('radix4.wgsl').read_bytes()).hexdigest()
    device = None
    for path, order in [(forward, 'forward'), (reverse, 'reverse')]:
        run = json.loads(Path(path).read_text())
        assert run['hashes'] == hashes and run['order'] == order
        assert run['resident'] and run['n'] == 65536
        adapter = (run['vendor'], run['architecture'])
        assert device is None or device == adapter
        device = adapter
        names = entries if order == 'forward' else entries[::-1]
        assert list(run['setup']) == names and len(run['samples']) == 37 * len(names)
        times = {name: [] for name in names}
        for i, row in enumerate(run['samples']):
            r, offset = divmod(i, len(names))
            name = names[(r + offset) % len(names)]
            assert (row['round'], row['name'], row['index']) == (r, name, r % 3)
            steps = [8, 8] if name.startswith('radix4') else [2, 7, 7]
            if '@axis' in name:
                cut = int(name.split('@axis')[1])
                steps = [cut, 16-cut]
                assert run['setup'][name]['threads'] == [256, 256]
            assert run['setup'][name]['steps'] == steps
            if '@tiles' in name:
                assert run['setup'][name]['threads'] == int(name[-1])*64
            assert len(row['passNs']) == len(steps) and min(row['passNs']) > 0
            assert sum(row['passNs']) == row['ns'] <= row['spanNs'] and row['ms'] > 0
            if r:
                times[name].append((row['ns']/1000, row['spanNs']/1000, row['ms']))
        if calibration and order == 'forward':
            assert adapter == ('amd', 'rdna-3')
            source = (emit.parent / 'src/lib.fe').read_text()
            prices, = re.findall(r'const AXIS_NS: \[u32;3\] = \[([0-9,]+)\]', source)
            for cut, price in zip([6, 8, 10], map(int, prices.split(',')), strict=True):
                values = [row['ns'] for row in run['samples']
                          if row['round'] and row['name'] == f'radix4@1@axis{cut}']
                assert len(values) == 36 and abs(median(values)-price) <= 0.5
        print(*device, order, 'GPU us, span us, wall ms, paired GPU ratio to manual')
        for name in entries:
            ratio = median(a[0]/b[0] for a, b in zip(times[name], times[NAMES[1]], strict=True))
            print(name, *(round(median(col), 3) for col in zip(*times[name])), round(ratio, 3))


if __name__ == '__main__':
    if not __debug__:
        raise RuntimeError('Enable assertions')
    report(*sys.argv[1:])
