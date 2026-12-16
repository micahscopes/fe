"""Read a mirrored 4M stage-specialization sweep and two upstream runs."""
from pathlib import Path
from statistics import median
import math
import sys

folder = Path(sys.argv[1])
devices = set()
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
        assert "mixed22 CTFE [7, 2, 7, 2, 4]" in err
        assert "mixed22 Fe selected 4 tiles" in err
        for mode in [2, 7]:
            assert f"mixed22 {mode} dense verified 4194304" in err
        target = ["mixed22", "7"]
    rows = [line.split() for line in log if line.split()[:2] == target]
    assert [int(row[2]) for row in rows] == list(range(11))
    for _, _, _, gpu, host in rows[1:]:
        sample = (1000 * float(gpu), float(host))
        assert all(math.isfinite(t) and t > 0 for t in sample)
        results[key].append(sample)

assert len(devices) == 1
print(devices.pop())
print("probe | samples | device µs | host ms")
for key, samples in results.items():
    device, host = map(median, zip(*samples))
    print(f"{key} | {len(samples)} | {device:.3f} | {host:.3f}")
