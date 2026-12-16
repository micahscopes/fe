"""Solve every cover without pruning and check the resulting GPU mask tables."""
from functools import cache
import json
from pathlib import Path
from statistics import median
import sys

from joint_access import access, estimates, masks, train
from joint_report import calibrate, covers


def model(logs, shaders):
    fees, penalty, gap = calibrate(logs)
    for start, width in sorted(fees):
        if width == 7:
            predict = train(logs, shaders, start)[1]
            fees[start, width] = round(predict(0)*1000), round((predict(1)-predict(0))*1000)
            print('group fee', start, fees[start, width])
    return fees, penalty, gap


def solve(widths, fees, penalty, gap):
    rates = []
    base = (len(widths)-1)*gap
    for width in widths:
        start = len(rates)
        fixed, price = fees[start, width]
        base += fixed
        for step in range(width):
            x = 3 + ((7 >> step) << 9)
            moving = (((x >> start) << step | (7 % (1 << step))) << start) | (x % (1 << start))
            rates.append((price, moving if width == 7 else 0))

    def charge(i, k, j):
        price, moving = rates[k]
        low = (1 << k)-(1 << i)
        high = (1 << (16-k))-(1 << (16-j))
        a = 1 << k if low & moving else low
        b = 1 << (16-k) if (high << k) & moving else high
        units = (a*b)//(32 if moving else 1)
        lost = penalty if widths[0] == 2 and k == 1 and j != 2 else 0
        return units*price + lost, low | (high << k)

    @cache
    def best(i, j):
        if i+1 == j:
            return 0, ()
        def split(k):
            a, left = best(i, k)
            b, right = best(k, j)
            cost, bits = charge(i, k, j)
            return a+b+cost, left+(bits,)+right
        return min(map(split, range(i+1, j)), key=lambda item: item[0])

    cost, row = best(0, 16)
    lower = sum(charge(k-1, k, k+1)[0] for k in range(1, 16))
    assert lower <= cost
    print(widths, base+cost, base+lower)
    return base+cost, widths, [65535, *row]


def validate(logs, shaders, visible, winner):
    cost, widths, row = winner
    assert cost == (319479238 if visible else 284214933)
    label = 'publish' if visible else 'private'
    shader = 'active_visible_round' if visible else 'active_private_round'
    assert masks(shaders/f'{shader}.wgsl') == row
    for i, width in enumerate(widths):
        if width == 7:
            start = sum(widths[:i])
            counts = access(row, start)
            assert counts[:2] == estimates(row, start)
            print(label, start, 'phases, active, addresses, regions', counts)

    for order in 'fr':
        run = json.loads((logs/f'joint-active-{label}{order}.json').read_text())
        assert run['visible'] == visible and run['reverse'] == (order == 'r')
        assert (run['vendor'], run['architecture']) == ('amd', 'rdna-3')
        assert run['resident'] and run['n'] == 65536 and len(run['samples']) == 111
        seen = {}
        for name, setup in run['setup'].items():
            _, mode, variant, *suffix = name.split('@')
            assert suffix == (['exposed'] if visible else [])
            if visible:
                assert setup['checkedPublishedWords'] == 65536
            assert tuple(setup['steps']) == widths
            assert setup['schedule'] == (221 if visible else 62)
            if variant != 'baseline':
                assert mode == 'joint' and setup['command'] == 0xfffffff6
            rows = [r for r in run['samples'] if r['name'] == name]
            assert [r['round'] for r in rows] == list(range(37))
            assert all(r['index'] == r['round']%3 and len(r['passNs']) == len(widths)
                       and sum(r['passNs']) == r['ns'] <= r['spanNs'] for r in rows)
            seen[variant] = [r['ns'] for r in rows[1:]]
            print(label, order, variant, 'GPU us, span us, wall ms',
                  *(round(median(r[k] for r in rows[1:])/u, 3)
                    for k, u in [('ns', 1000), ('spanNs', 1000), ('ms', 1)]))
        assert set(seen) == {'baseline', 'scalar', 'active'}
        for other in ('baseline', 'scalar'):
            diff = [a-b for a, b in zip(seen['active'], seen[other])]
            print('active minus', other, 'paired us', median(diff)/1000,
                  'wins', sum(t < 0 for t in diff))


if __name__ == '__main__':
    logs, shaders = map(Path, sys.argv[1:])
    prices = model(logs, shaders)
    results = [solve(ws, *prices) for ws in covers()]
    for visible in (False, True):
        winner = min(r for r in results if not visible or r[1][0] == 1)
        validate(logs, shaders, visible, winner)
