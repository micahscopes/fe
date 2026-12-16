"""Verify the captured programs, input, oracle and full paired run order."""
import json
import math
import subprocess
import sys
from pathlib import Path
from statistics import median

pack = Path(__file__).with_name("price-observations.mjs")


def verify(run, manifest, order):
    assert run["manifest"] == manifest and run["order"] == order
    reverse = order == "reverse"
    samples = run["samples"]
    assert len(samples) == 48
    pairs = {k: [] for k in manifest["checkpoints"]}
    it = iter(samples)
    for r in range(12):
        for j in ([1, 0] if reverse else [0, 1]):
            k = manifest["checkpoints"][j]
            pair = [None, None]
            for mode in ([1, 0] if (r+j+reverse) % 2 else [0, 1]):
                row = next(it)
                assert (row["round"], row["k"], row["mode"]) == (r, k, mode)
                ns = row["ns"]
                assert len(ns) == len(manifest["routes"][j][mode])
                assert all(type(x) is int and x > 0 for x in ns)
                assert type(row["span"]) is int and row["span"] >= sum(ns)
                assert math.isfinite(row["ms"]) and row["ms"] > 0
                pair[mode] = (sum(ns), row["span"], row["ms"])
            pairs[k].append(pair)
    return pairs


def report(directory, captures):
    device = None
    for kind in ("rounds", "chains", "packed"):
        manifest = json.loads(subprocess.check_output(["node", pack, directory, kind, "manifest"]))
        for order in ("forward", "reverse"):
            run = json.loads((captures / f"price-{kind}-{order}.json").read_text())
            identity = (run["vendor"], run["architecture"])
            if device is None:
                device = identity
                print(*device, "retained vs split, GPU ns, span ns, upload to mapped ms")
            assert identity == device
            for k, pairs in verify(run, manifest, order).items():
                print(kind, k, order)
                for i in range(3):
                    values = [(a[i], b[i]) for a, b in pairs]
                    print(*(round(median(xs), 3) for xs in zip(*values)),
                          "paired", round(median(b/a for a,b in values), 3),
                          "wins", sum(a < b for a,b in values))


if __name__ == "__main__":
    report(Path(sys.argv[1]), Path(sys.argv[2]))
