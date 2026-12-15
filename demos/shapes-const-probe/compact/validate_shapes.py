"""Compare held-out three-pass runs with the frozen CTFE calibration."""
from collections import defaultdict
from itertools import product
from math import isfinite
from pathlib import Path
from statistics import median
import sys

from native_costs import collect, covers
from shape_costs import outgoing


def validate(folder):
    calibration = (folder / "price-shapes.log").read_text().splitlines()
    shapes = ["b65536", "l65536", "r65536"]
    tags = ["277", "727", "772"]
    predicted, adjusted = {}, {}
    for shape in shapes:
        costs, gap = collect(calibration, shape, 16)
        gaps = outgoing(calibration, shape)
        for score, path in covers(costs, gap, 16):
            if len(path) == 3:
                key = shape, "".join(map(str, path))
                predicted[key] = score
                adjusted[key] = score - 2*gap + sum(gaps[w] for w in path[:-1])
    assert set(predicted) == set(product(shapes, tags))
    device, host = defaultdict(list), defaultdict(list)
    for index in range(9):
        lines = (folder / f"validate-{index}.log").read_text().splitlines()
        assert lines[0] == calibration[0]
        a, b = index % 3, index // 3
        order = product(shapes[a:] + shapes[:a], tags[b:] + tags[:b])
        rows = iter(lines[1:])
        for key in order:
            times = []
            for i in range(11):
                shape, tag, trial, gpu, wall = next(rows).split()
                assert (shape, tag) == key and int(trial) == i
                pair = float(gpu)*1000, float(wall)*1000
                assert all(isfinite(x) and x > 0 for x in pair)
                if i:
                    times.append(pair)
            gpu, wall = map(median, zip(*times))
            device[key].append(gpu)
            host[key].append(wall)
        assert next(rows, None) is None
    print(calibration[0], "microseconds, median of nine block medians")
    print("shape path pooled outgoing GPU min_GPU max_GPU host")
    for key, values in device.items():
        print(*key, *(f"{v:.3f}" for v in (predicted[key]/1000, adjusted[key]/1000, median(values),
                                          min(values), max(values), median(host[key]))))
    for label, model in [("pooled", predicted), ("outgoing", adjusted)]:
        errors = [abs(model[k]/1000 - median(v)) for k, v in device.items()]
        print(label, "mean absolute error", round(sum(errors)/len(errors), 3))
    for tag in tags:
        values = [device[shape, tag][i] for shape in shapes for i in range(9)]
        wins = sum(device[shape, tag][i] == min(device[shape, t][i] for t in tags)
                   for shape in shapes for i in range(9))
        print(tag, "median GPU", round(median(values), 3), "fastest including ties", wins, "/ 27")


if __name__ == "__main__":
    validate(Path(sys.argv[1]))
