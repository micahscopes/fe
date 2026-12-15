"""Rebuild the measured CTFE fixture and independently enumerate every cover."""
import collections
import json
from pathlib import Path
import statistics
import sys


def collect(folder):
    costs = collections.defaultdict(list)
    gaps = []
    for width in (1, 2, 4):
        for offset in range(width):
            path = folder / f"cal-{width}-{offset}.json"
            report = json.loads(path.read_text())
            assert report["resident"] and report["n"] == 65536
            trials = [x for x in report["samples"] if x["round"]]
            assert len(trials) == 10
            per_gap = []
            for sample in trials:
                start = 0
                times = sample["passNs"]
                assert sum(times) == sample["ns"]
                for step, ns in zip(map(int, sample["name"].split("@s")[1]), times, strict=True):
                    assert step in (1, 2, 4) and ns > 0
                    costs[start, step].append(ns)
                    start += step
                assert start == 16
                per_gap.append((sample["spanNs"] - sample["ns"]) / (len(times)-1))
            gaps.append(statistics.median(per_gap))
    assert len(costs) == 16+15+13
    return {key: round(statistics.median(vals)) for key, vals in costs.items()}, round(statistics.median(gaps))


def covers(start, costs):
    if start == 16:
        yield 0, ()
    for step in (1, 2, 4):
        if (start, step) in costs:
            for total, rest in covers(start + step, costs):
                yield total + costs[start, step], (step,) + rest


if __name__ == "__main__":
    evidence = Path(sys.argv[1])
    costs, boundary = collect(evidence)
    print("Boundary ns", boundary)
    for i in range(16):
        print([costs.get((i, w), 0) for w in (1, 2, 4)])
    candidates = list(covers(0, costs))
    print("Complete covers", len(candidates))
    for mode, penalty in [("measured", boundary), ("sensitivity", 7500)]:
        best, path = min((ns + penalty*(len(seq)-1), seq) for ns, seq in candidates)
        print(mode, best, path)
        receipt = evidence / f"interval-{mode}.json"
        if receipt.exists():
            report = json.loads(receipt.read_text())
            assert report["setup"]["b65536@"+mode]["steps"] == list(path)
            print("Verified emitted schedule")
