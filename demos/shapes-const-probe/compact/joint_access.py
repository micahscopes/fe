"""Count cooperative table requests in the emitted four-tile layout.

A group of 32 contiguous invocations and a 64-byte region are modelling
choices. These counts are not measurements of hardware memory traffic.
"""
import json
from pathlib import Path
import re
from statistics import mean, median

from joint_report import covers
import sys


def masks(shader):
    text = shader.read_text()
    assert 'physical_lane % 4u' in text and 'physical_lane / 4u' in text
    values = re.findall(r'array<u32, 16>\(([^)]*)\)', text)
    row, = values
    return [int(x.strip().removesuffix('u')) for x in row.split(',')]


def access(row, start):
    scales = active = addresses = lines = 0
    for step in range(7):
        d = start+step
        mask = row[d]
        low = (1 << d)-1
        for wave in range(1024):
            a, b = set(), set()
            for physical in range(32*wave, 32*wave+32):
                group = (physical//256)*4 + (physical%4)
                lane = (physical%256)//4
                base = group + ((lane >> step) << 9)
                slot = (((base >> start) << step | (lane % (1 << step))) << start) | (base % (1 << start))
                u = slot & mask & low
                x = u*((slot & mask) >> d)
                y = u*(((slot+32768) & mask) >> d)
                scales += (x != 0) + (y != 0)
                a.add(x)
                b.add(y)
            for group in (a,b):
                active += group != {0}
                addresses += len(group)
                lines += len({(1+e)//16 for e in group})
    return scales, active, addresses, lines


def estimates(row, start):
    scales = active = 0
    for step in range(7):
        d = start+step
        # Among 32 striped invocations, two low group bits and three
        # low lane bits vary. Project those bits through the digit insert.
        moving = 0
        for group, lane in ((3, 0), (0, 7)):
            base = group + ((lane >> step) << 9)
            moving |= (((base >> start) << step | (lane % (1 << step))) << start) | (base % (1 << start))
        low = row[d] & ((1 << d)-1)
        high = row[d] ^ low
        def count(variable):
            # Two disjoint masks. If a varying bit intersects a mask,
            # some invocation can make that digit nonzero in every group.
            left = 65536 if variable & low else 65536-(65536 >> low.bit_count())
            right = 65536 if variable & high else 65536-(65536 >> high.bit_count())
            return left*right//65536
        scales += count(0)
        active += count(moving)//32
    return scales, active


def fit(samples, xs):
    variance = sum((v-mean(xs))**2 for v in xs)
    slope = 0 if not variance else max(0, sum(
        (a-mean(xs))*(b-mean(samples)) for a,b in zip(xs, samples))/variance)
    return lambda v: mean(samples) + slope*(v-mean(xs))


def train(logs, shaders, start):
    times = [[] for _ in range(8)]
    for steps in covers():
        for i, w in enumerate(steps):
            if w != 7 or sum(steps[:i]) != start:
                continue
            for order in 'fr':
                name = ''.join(map(str, steps))
                data = json.loads((logs/f'joint-{name}{order}.json').read_text())
                for sample in data['samples']:
                    if sample['round']:
                        block = int(sample['name'].split('@')[2][5:])
                        times[block].append(sample['passNs'][i])
    xs = [estimates(masks(shaders/f'tile{i}.wgsl'), start) for i in range(8)]
    return [fit(list(map(median, times)), values) for values in zip(*xs)]


if __name__ == '__main__':
    logs, shaders = map(Path, sys.argv[1:])
    errors = [[],[]]
    print('reader variant start median_ns phases active_groups distinct_words regions phase_pred_ns active_pred_ns')
    for mode, steps in [('private', [2,7,7]), ('publish', [1,7,1,7])]:
        logs_pair = [json.loads((logs/f'joint-{mode}{o}.json').read_text()) for o in 'fr']
        for variant, shader in [('baseline','cached4'),('both', 'private_round' if mode=='private' else 'visible_round')]:
            row = masks(shaders/(shader+'.wgsl'))
            samples = [s for log in logs_pair for s in log['samples']
                       if s['round'] and s['name'].split('@')[2] == variant]
            assert len(samples) == 72
            for k, width in enumerate(steps):
                if width == 7:
                    start = sum(steps[:k])
                    t = median(s['passNs'][k] for s in samples)
                    items = access(row, start)
                    assert items[:2] == estimates(row, start)
                    predicted = [round(f(v)) for f,v in zip(train(logs, shaders, start), items)]
                    for i,p in enumerate(predicted):
                        errors[i].append(abs(p-t))
                    print(mode, variant, start, t, *items, *predicted)
    print('Mean absolute error in ns (phases, active groups)', *map(mean, errors))
