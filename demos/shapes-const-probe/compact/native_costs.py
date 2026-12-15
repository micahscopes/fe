"""Rebuild the native calibration and independently enumerate every cover."""
import ast
from collections import defaultdict
from pathlib import Path
from statistics import median
import sys

WIDTHS = (1, 2, 4, 7)


def collect(lines, name, depth):
    samples = defaultdict(list)
    gaps = []
    position = 0
    trials = 0
    total = 0
    for line in lines:
        row = line.split()
        if row[:2] == ["sample", name]:
            trial, start, width, ns, gap = map(int, row[2:])
            assert trial == trials % 10 + 1 and position == start
            assert width in WIDTHS and ns > 0 and gap >= 0
            samples[start, width].append(ns)
            position += width
            total += ns + gap
            if start:
                gaps.append(gap)
        elif row[0] == name and int(row[2]):
            assert position == depth and abs(total - float(row[3])*1e6) < 50
            trials += 1
            position = total = 0
    assert trials == sum(WIDTHS)*10 and position == 0
    costs = {}
    for start in range(depth):
        for width in WIDTHS:
            if start+width <= depth:
                vals = samples[start, width]
                assert len(vals) >= 10
                costs[start, width] = round(median(vals))
    return costs, round(median(gaps))


def covers(costs, gap, depth, start=0):
    if start == depth:
        yield 0, ()
        return
    for w in WIDTHS:
        if (start, w) in costs:
            price = costs[start, w] + (gap if start else 0)
            for rest, seq in covers(costs, gap, depth, start+w):
                yield price+rest, (w,) + seq


def verify_fixture(log):
    lines = log.read_text().splitlines()
    source = Path(__file__).with_name("src").joinpath("lib.fe").read_text()
    paths = {}
    for name, depth in [("b65536", 16), ("mixed22", 22)]:
        costs, gap = collect(lines, name, depth)
        marker = f"const RTX{depth}: u32 = native_schedule<{depth}>("
        table, boundary = ast.literal_eval("(" + source.split(marker)[1].split(")")[0] + ")")
        assert boundary == gap
        assert table == [[costs.get((i, w), 0) for w in WIDTHS] for i in range(depth)]
        price, paths[name] = min(covers(costs, gap, depth))
        print(name, "estimated ns", price, "best", paths[name])
    return paths


if __name__ == "__main__":
    lines = Path(sys.argv[1]).read_text().splitlines()
    print(lines[0])
    for name, depth in [("b65536", 16), ("mixed22", 22)]:
        costs, gap = collect(lines, name, depth)
        print(name, "boundary ns", gap)
        for i in range(depth):
            print([costs.get((i, w), 0) for w in WIDTHS])
        print("best", min(covers(costs, gap, depth)))
