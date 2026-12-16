"""Reconstruct the WebGPU interval prices and solve independently of Fe."""
from collections import defaultdict
from functools import cache
from itertools import product
import json
from pathlib import Path
from statistics import mean, median
import sys

from association_report import counts


def covers():
    for n in (3, 4):
        for steps in product((1, 2, 7), repeat=n):
            if sum(steps) == 16:
                yield steps


def calibrate(folder):
    samples = defaultdict(list)
    gaps = []
    for steps in covers():
        cover = ''.join(map(str, steps))
        for order in 'fr':
            log = json.loads((folder / f'joint-{cover}{order}.json').read_text())
            assert log['resident'] and log['n'] == 65536 and log['reverse'] == (order == 'r')
            assert (log['vendor'], log['architecture']) == ('amd', 'rdna-3')
            assert len(log['samples']) == 104
            for i in range(8):
                name = f'cached4@s{cover}@block{i}'
                if steps[0] == 1:
                    name += '@exposed'
                    assert log['setup'][name]['checkedPublishedWords'] == 65536
                rows = [s for s in log['samples'] if s['name'] == name]
                assert [r['round'] for r in rows] == list(range(13))
                for row in rows[1:]:
                    assert row['index'] == row['round'] % 3
                    assert sum(row['passNs']) == row['ns'] <= row['spanNs']
                    if steps[0] != 1:
                        gaps.append((row['spanNs']-row['ns'])/(len(steps)-1))
                    pos = 0
                    for width, t in zip(steps, row['passNs'], strict=True):
                        samples[pos, width, i].append(t)
                        pos += width

    layers = [counts(f'block{i}', per_layer=True) for i in range(8)]
    prices = {}
    for pos, width in sorted({(p, w) for p, w, _ in samples}):
        y = [median(samples[pos, width, i])*1000 for i in range(8)]
        if (pos, width) == (0, 2):
            # Only left-associated blocks admit the small opening kernel.
            base = mean(y[::2])
            penalty = max(0, round(mean(y[1::2])-base))
            rate = 0
        else:
            x = [sum(xs[pos:pos+width]) for xs in layers]
            variance = sum((v-mean(x))**2 for v in x)
            rate = 0 if not variance else max(0, round(sum(
                (a-mean(x))*(b-mean(y)) for a, b in zip(x, y))/variance))
            base = mean(y)-rate*mean(x)
        assert base > 0
        prices[pos, width] = round(base), rate
    return prices, penalty, round(median(gaps)*1000)


def solve(steps, prices, penalty, gap):
    base = gap*(len(steps)-1)
    rates = []
    for width in steps:
        cost, rate = prices[len(rates), width]
        base += cost
        rates += [rate]*width

    @cache
    def best(i, j):
        if i+1 == j:
            return 0, 'x'
        def split(k):
            a, l = best(i, k)
            b, r = best(k, j)
            n = (2**(k-i)-1)*(2**(j-k)-1)*2**(16-(j-i))
            opening = penalty if steps[0] == 2 and k == 1 and j != 2 else 0
            return a+b+n*rates[k]+opening, f'({l}{r})'
        return min(map(split, range(i+1, j)), key=lambda t: t[0])

    work, tree = best(0, 16)
    word = sum((3 if w == 7 else w) << (2*i) for i, w in enumerate(steps))
    return base+work, word, tree


def validation(folder, visible, optimum):
    label = 'publish' if visible else 'private'
    _, word, _ = optimum
    for order in 'fr':
        run = json.loads((folder/f'joint-{label}{order}.json').read_text())
        assert run['visible'] == visible and run['reverse'] == (order == 'r')
        assert (run['vendor'], run['architecture']) == ('amd','rdna-3')
        assert run['resident'] and run['n'] == 65536 and len(run['samples']) == 148
        seen = {}
        for name, setup in run['setup'].items():
            _, mode, variant, *suffix = name.split('@')
            assert suffix == (['exposed'] if visible else [])
            if visible:
                assert setup['checkedPublishedWords'] == 65536
            steps = list(map(int, mode[1:])) if variant == 'cover' else setup['steps']
            assert tuple(steps) in set(covers()) and (not visible or steps[0] == 1)
            if variant in ('cover', 'both'):
                encoded = sum((3 if w == 7 else w) << (2*i) for i,w in enumerate(steps))
                assert encoded == word
                if variant == 'both':
                    assert setup['command'] == 0xfffffff6 and setup['schedule'] == word
            rows = [r for r in run['samples'] if r['name'] == name]
            assert [r['round'] for r in rows] == list(range(37))
            assert all(r['index'] == r['round']%3 and len(r['passNs']) == len(steps)
                       and sum(r['passNs']) == r['ns'] <= r['spanNs'] for r in rows)
            seen[variant] = [r['ns'] for r in rows[1:]]
            print(label, order, variant, steps, *(round(median(r[k] for r in rows[1:])/u,2)
                  for k,u in [('ns',1000), ('spanNs',1000), ('ms',1)]))
        assert set(seen) == {'baseline','cover','shape','both'}
        diff = [a-b for a,b in zip(seen['both'],seen['baseline'])]
        print('paired GPU delta us', median(diff)/1000, 'wins', sum(t < 0 for t in diff))


if __name__ == '__main__':
    model = calibrate(Path(sys.argv[1]))
    print('penalty, gap', model[1:])
    for key, value in model[0].items():
        print(key, value)
    for cover in covers():
        print(cover, solve(cover, *model))

    if len(sys.argv) == 3 and sys.argv[2] == '--validate':
        for visible in (False, True):
            optimum = min(solve(ws, *model) for ws in covers() if not visible or ws[0] == 1)
            validation(Path(sys.argv[1]), visible, optimum)
