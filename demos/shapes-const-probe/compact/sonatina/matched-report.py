"""Check the complete matched CUDA experiment before reporting any ratios."""
from collections import defaultdict
from itertools import product
from pathlib import Path
from statistics import median
from sys import argv

if not __debug__:
    raise SystemExit("Run without -O to validate the logs")

counts = (1, 2, 8, 64)
nodes = {"sppark": 3, "grid@measured": 2, "axes@measured": 2}
rounds = 24
if argv[2:] in (["--large"], ["--compact"]):
    counts = (1,)
    nodes = {"sppark": 4, "877": 3, "787": 3, "778": 3}
    if argv[2:] == ["--compact"]:
        rounds = 48
        nodes.update({"compact-877": 3, "compact-787": 3, "compact-778": 3, "compact-11+11": 2})
elif argv[2:] in (["--placements"], ["--private"]):
    counts = (1,)
    rounds = 42
    nodes = {"sppark": 4, **{f"low-{n}-11+11": 2 for n in (0,1,2,3,5,11)}}
    if argv[2:] == ["--private"]:
        nodes = {"sppark": 4, **{f"private-{n}-11+11": 2 for n in range(6)}}
elif argv[2:]:
    raise SystemExit("Expected LOGS [--large|--compact|--placements|--private]")
methods = ("direct", "graph")
variants = list(product(nodes, counts, methods))
samples = defaultdict(list)
device = None
for run in range(1, 5):
    path = Path(argv[1]) / f"matched-{run}.log"
    header, *lines = path.read_text().splitlines()
    device = device or header
    assert header == device and header.startswith("CUDA ")
    for name, n in product(nodes, counts):
        assert lines.pop(0) == f"nodes {name} {n} {n * nodes[name]}"
    assert len(lines) == rounds * len(variants)
    for position, line in enumerate(lines):
        kind, name, method, count, index, vector, gpu, host = line.split()
        r, j = divmod(position, len(variants))
        offset = (j + 1) // 2 if j % 2 else -(j // 2)
        key = name, int(count), method
        assert key == variants[(r + 3 + offset) % len(variants)]
        assert kind == "batch" and int(index) == r and int(vector) == r % 3
        assert min(int(gpu), int(host)) > 0
        samples[key].append((int(gpu) / int(count) / 1000, int(host) / int(count) / 1000))

print(device)
print(f"per transform in microseconds, median of {4*rounds} batches")
print("rows method name              gpu      host   gpu/sppark host/sppark")
for n, method in product(counts, methods):
    for name in nodes:
        values = samples[name, n, method]
        assert len(values) == 4 * rounds
        gpu, host = map(median, zip(*values))
        ref_gpu, ref_host = map(median, zip(*samples["sppark", n, method]))
        print(f"{n:4} {method:6} {name:14} {gpu:8.3f} {host:9.3f} "
              f"{gpu/ref_gpu:10.3f} {host/ref_host:11.3f}")

print(counts[-1], "rows, per-run device medians in microseconds")
for method, name in product(methods, nodes):
    values = samples[name, counts[-1], method]
    medians = [median(gpu for gpu, _ in values[i:i+rounds]) for i in range(0, 4*rounds, rounds)]
    print(f"{method:6} {name:14}", *(f"{m:7.3f}" for m in medians))
