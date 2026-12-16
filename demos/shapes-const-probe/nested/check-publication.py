"""Replay physical scan routes on ordered lists, then audit the two timing captures."""
from pathlib import Path
from statistics import median
from math import isfinite
import json
import re
import subprocess
import sys


def calls(source):
    plans = []
    for line in source.splitlines():
        if ' = routed_steps(' not in line:
            continue
        arrays = re.findall(r'array<u32, 16>\(([^()]+)\)', line)
        layout, *routes = [[int(x) for x in re.findall(r'(\d+)u', a)] for a in arrays]
        assert sorted(layout) == list(range(16))
        assert len(routes) == 4 and all(len(r) == 16 and max(r) < 16 for r in routes)
        match = re.search(r'\), (\d+)u, (\d+)u\);$', line)
        start, end = map(int, match.groups())
        assert start < end <= 4
        plans.append((layout, routes, start, end))
    return plans


def replay(plan, values):
    layout, routes, start, end = plan
    physical = [None]*16
    for i, slot in enumerate(layout):
        physical[slot] = values[i]
    for d in range(start, end):
        physical = [physical[left] + v if left != i else v
                    for i, (left, v) in enumerate(zip(routes[d], physical, strict=True))]
    return [physical[k] for k in layout]


def check(directory, forward, reverse):
    directory = Path(directory)
    source = lambda name: (directory / ('scan_' + name + '.wgsl')).read_text()
    first, last = calls(source('saved'))
    assert first[2:] == (0, 2) and last[2:] == (2, 4)
    assert first == calls(source('boundary'))[0]
    assert [last] == calls(source('resume'))
    block = replay(first, [(i,) for i in range(16)])
    assert block == [tuple(range(i-i%4, i+1)) for i in range(16)]
    assert [()] + replay(last, block) == [tuple(range(i)) for i in range(17)]
    tool = Path(__file__).with_name('time-publication.mjs')
    hashes = json.loads(subprocess.check_output(['node', tool, directory, 'hashes']))
    text = (tool.parent/'src/lib.fe').read_text()
    prices = list(map(int, re.search(r'const SCAN_NS: \[u32;2\] = \[(\d+),(\d+)\]', text).groups()))
    for order, file in enumerate([forward, reverse]):
        run = json.loads(Path(file).read_text())
        assert run['hashes'] == hashes and run['rows'] == 4096
        assert (run['vendor'], run['architecture']) == ('amd', 'rdna-3')
        assert run['order'] == ['forward', 'reverse'][order]
        assert len(run['samples']) == 50
        by_route = [[], []]
        for i, sample in enumerate(run['samples']):
            r, pos = divmod(i, 2)
            route = (r + pos + order) % 2
            assert sample['r'] == r and sample['route'] == [[0], [1, 2]][route]
            ns, ms = sample['ns'], sample['ms']
            assert len(ns) == route+1 and all(isinstance(n, int) and n > 0 for n in ns)
            assert isfinite(ms) and ms > 0
            if r:
                by_route[route].append((sum(ns), ms))
        print(run['order'], 'GPU ns, wall ms')
        for i, rows in enumerate(by_route):
            gpu, wall = map(median, zip(*rows))
            if order == 0:
                assert int(gpu+0.5) == prices[i]
            print(['retained', 'boundary'][i], gpu, round(wall, 3))
        for k in range(2):
            pairs = list(zip(*by_route, strict=True))
            print(['GPU', 'wall'][k], 'paired speedup',
                  round(median(b[k]/a[k] for a,b in pairs), 3),
                  'wins', sum(a[k] < b[k] for a,b in pairs))


if __name__ == '__main__':
    if not __debug__:
        raise RuntimeError('Enable assertions')
    check(*sys.argv[1:])
