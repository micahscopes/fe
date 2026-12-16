"""Check acknowledged snapshot runs against an independent trace of the same bundle."""
from hashlib import sha256
import json
from math import isfinite
from pathlib import Path
from statistics import median
import sys


def load(path):
    return json.loads(Path(path).read_text())


def report(bundle, receipt, forward, reverse):
    digest = sha256(Path(bundle).read_bytes()).hexdigest()
    trace = load(receipt)
    names = ["groups@exposed", "prefix@exposed"]
    steps = [[1, 7, 1, 7], [8, 8]]
    adapter = rounds = None
    for order, path in enumerate([forward, reverse]):
        run = load(path)
        assert run["sha256"] == digest and run["reverse"] is bool(order)
        if order == 0:
            adapter, rounds = run["adapter"], run["rounds"]
        assert adapter == run["adapter"] and rounds == run["rounds"]
        assert rounds >= 2 and rounds % 2 == 0
        assert len(run["samples"]) == 2 * (rounds + 1)
        times = [[], []]
        for i, sample in enumerate(run["samples"]):
            r, pos = divmod(i, 2)
            j = (r + pos + order) % 2
            key = names[j]
            assert sample["name"] == key and sample["round"] == r
            assert sample["plan"] == trace["setup"][key]
            assert sample["plan"]["steps"] == steps[j]
            assert sample["trace"] == trace["traces"][key]
            assert [row[-1] for row in sample["trace"]] == ([[1, 0, 0, 2], [4, 2]][j] * 3)
            maps, checks = sample["maps"], sample["checks"]
            assert len(maps) == 1 + 3 * len(steps[j]) and len(checks) == 6
            assert [v for v, _ in sample["inputs"]] == list(range(3))
            inputs = [ms for _, ms in sample["inputs"]]
            assert all(isfinite(ms) and ms >= 0 for ms in maps + checks + inputs)
            wall = sample["ms"]
            other = wall - sum(maps + checks + inputs)
            assert isfinite(wall) and wall > 0 and other >= -0.001
            if r:
                times[j].append((wall, sum(maps), sum(checks), sum(inputs), other))
        pairs = list(zip(*times, strict=True))
        print(*adapter, "reverse" if order else "forward", rounds, "pairs after warmup")
        print("ms per three vectors: cut, saved, paired saving")
        for k, label in enumerate(["wall", "submit through map", "copy and verify", "inputs", "other"]):
            print(label, *(round(median(values), 3) for values in (
                [a[k] for a, b in pairs], [b[k] for a, b in pairs], [a[k]-b[k] for a, b in pairs])))
        print("paired wall speedup", round(median(a[0]/b[0] for a, b in pairs), 3),
              "saved faster", sum(b[0] < a[0] for a, b in pairs))


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Enable assertions")
    report(*sys.argv[1:])
