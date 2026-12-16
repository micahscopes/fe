"""Read a mirrored 4M stage-specialization sweep and two upstream runs."""
from pathlib import Path
from statistics import median
import ast
import math
import sys

folder = Path(sys.argv[1])
devices = set()
plans = set()
order = ["shared-auto", "generated-auto", "placed-auto"]
results = {key: [] for key in [*order, "cuda"]}
for i, key in enumerate(order + order[::-1] + ["cuda"] * 2, 1):
    stem = folder / f"placed-{i}-{key}"
    log = stem.with_suffix(".log").read_text().splitlines()
    err = stem.with_suffix(".err").read_text().splitlines()
    if key == "cuda":
        devices.add(err[0].split(" CUDA")[0])
        target = ["4194304", "NN"]
    else:
        devices.add(log.pop(0))
        plan, = (line for line in err if line.startswith("mixed22 CTFE "))
        layout, = (line for line in err if line.startswith("mixed22 Fe selected "))
        widths = tuple(ast.literal_eval(plan.removeprefix("mixed22 CTFE ")))
        if "per pass " in layout:
            tiles = tuple(ast.literal_eval(layout.split("per pass ")[1]))
        else:
            tiles = (int(layout.split()[3]),) * widths.count(7)
        assert len(tiles) == widths.count(7) and sum(widths) == 22
        assert all(type(t) is int and t in (1, 2, 4) for t in tiles)
        assert all(type(w) is int and w in (1, 2, 4, 7) for w in widths)
        plans.add((tiles, widths))
        for mode in (2, max(widths)):
            assert f"mixed22 {mode} dense verified 4194304" in err
        target = ["mixed22", str(max(widths))]
    rows = [line.split() for line in log if line.split()[:2] == target]
    assert [int(row[2]) for row in rows] == list(range(11))
    for _, _, _, gpu, host in rows[1:]:
        sample = (1000 * float(gpu), float(host))
        assert all(math.isfinite(t) and t > 0 for t in sample)
        results[key].append(sample)

assert len(devices) == 1
assert len(plans) == 1, "cannot compare runs with different schedules"
tiles, widths = plans.pop()
print(devices.pop(), tiles, "tiles", widths)
print("probe | samples | device µs | host ms")
for key, samples in results.items():
    device, host = map(median, zip(*samples))
    print(f"{key} | {len(samples)} | {device:.3f} | {host:.3f}")
