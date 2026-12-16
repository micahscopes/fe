"""Compare wall times in alternated runs of the five-profile explorer."""
from pathlib import Path
from statistics import median
import json
import sys


def report(run):
    assert run["adapter"] == ["amd", "rdna-3"]
    samples = run["samples"]
    assert len(samples) >= 6 and len(samples) % 2 == 0
    for i, sample in enumerate(samples):
        assert sample["round"] == i // 2 and sample["index"] == (i // 2 + i) % 2
        assert sample["total"] >= sample["ms"] > 0
        for field, count in (("maps", 13), ("checks", 6), ("inputs", 3)):
            assert len(sample[field]) == count and min(sample[field]) >= 0
        assert sum(sum(sample[f]) for f in ("maps", "checks", "inputs")) <= sample["ms"] + 0.01
    a, b = run["receipts"]
    assert len(a["setup"]) == len(b["setup"]) == 5
    for k in a["setup"]:
        changed = k == "cached@exposed" and run["mode"] == "schedule"
        for part in ("setup", "traces"):
            assert (a[part][k] != b[part][k]) == changed
    first, second = (run["hashes"][str(i)] for i in (0, 1))
    assert (first["base"] != second["base"]) == (run["mode"] == "schedule")
    assert (first["wasm"] == second["wasm"]) == (run["mode"] == "repeat")
    print(run["mode"], len(samples) // 2 - 1, "pairs after warm-up")
    for key in ("total", "ms", "maps", "checks", "inputs"):
        def values(index):
            return [sum(s[key]) if isinstance(s[key], list) else s[key]
                    for s in samples[2:] if s["index"] == index]
        left, right = values(0), values(1)
        delta = [b - a for a, b in zip(left, right, strict=True)]
        print(key, "medians ms", round(median(left), 3), round(median(right), 3),
              "paired delta", round(median(delta), 3), "faster pairs", sum(d < 0 for d in delta))


if __name__ == "__main__":
    for name in sys.argv[1:]:
        report(json.loads(Path(name).read_text()))
