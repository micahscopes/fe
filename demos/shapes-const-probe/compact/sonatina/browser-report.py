"""Validate the ten WebGPU replays and the two interleaved timing controls."""
from collections import defaultdict
from itertools import product
from json import loads
from pathlib import Path
from statistics import median
from sys import argv

if not __debug__:
    raise SystemExit("Run without -O to validate replay results")

root = Path(argv[1])
receipt = loads((Path(__file__).resolve().parents[1] / "verification/orbit-trace.json").read_text())
timed = ["grid@measured", "axes@measured"]
devices = set()
counts = [1, 8, 32]


def read(key, variant="units", run=None):
    prefix = "" if run is None else f"{run}-"
    data = loads((root / f"web-{prefix}{variant}-{key}.json").read_text())
    assert data["key"] == key and data["specialize"] is (variant == "units")
    devices.add((data["vendor"], data["architecture"]))
    steps = receipt["setup"][key]["steps"]
    assert data["widths"] == steps and sum(steps) == 16
    cuts = []
    for row in receipt["traces"][key][:len(steps)]:
        start, width, *_, publication = row
        if publication == 4:
            cuts.append(start + 1)
        cuts.append(start + width)
    assert data["published"] == cuts
    assert data["vectors"] == 3 and data["trace"] == 3 * 65536 * 16
    assert data["scheduled"] == 3 * 65536 * len(cuts)
    return data


logs = [read(key, run=1 if key in timed else None) for key in receipt["setup"]]
times = defaultdict(list)
for key, variant, run in product(timed, ["generic", "units"], range(1, 5)):
    samples = read(key, variant, run)["samples"]
    assert len(samples) == 36
    for i, (r, count, gpu, host) in enumerate(samples):
        assert r == i // 3 and count == counts[(r + i % 3) % 3]
        assert gpu > 0 and host > 0
        times[key, variant, count].append((gpu / 1000, host / 1000))
    for i in range(0, len(samples), 3):
        by_count = {n: (gpu, host) for _, n, gpu, host in samples[i:i+3]}
        times[key, variant, "slope"].append(
            tuple((b - a) / 24000 for a, b in zip(by_count[8], by_count[32])))
assert len(devices) == 1
print(*devices.pop(), len(logs), "profiles", sum(x["trace"] for x in logs), "trace words",
      sum(x["scheduled"] for x in logs), "scheduled words")
print("profile        variant    count     n   gpu_us/transform   upload_to_map_us")
for (key, variant, count), series in times.items():
    assert len(series) == 48
    gpu, host = map(median, zip(*series))
    # The slope is an incremental cost. Only count 1 measures a full round trip
    # for one transform. Larger counts share a single upload and readback.
    print(f"{key:14} {variant:10} {str(count):5} {len(series):5}",
          f"{gpu / count if count != 'slope' else gpu:18.3f}",
          f"{host:18.3f}" if count != "slope" else "                 -")
