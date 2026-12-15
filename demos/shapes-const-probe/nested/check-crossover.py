"""Replay two training and two held-out WebGPU receipts against the Fe profile."""
import json
import math
from pathlib import Path
import statistics
import sys


def read(path, names):
    receipt = json.loads(Path(path).read_text())
    assert (receipt["vendor"], receipt["architecture"]) == ("amd", "rdna-3")
    samples = {}
    for sample in receipt["samples"]:
        size, name = sample["count"], sample["name"]
        assert name in names and size > 0 and sample["ns"] > 0
        series = samples.setdefault(size, {}).setdefault(name, [])
        assert sample["round"] == len(series)
        series.append(sample)
    for row in samples.values():
        assert set(row) == names
        assert all(len(values) == 13 for values in row.values())
    return samples


def price(runs, size, name):
    return statistics.median(r["ns"] for run in runs for r in run[size][name][1:])


direct, batch, adaptive = "inverse_direct", "inverse_roomy", "inverse_selected"
training = [read(f, {direct, batch, "inverse_tight"}) for f in sys.argv[1:3]]
tests = [read(f, {direct, batch, adaptive}) for f in sys.argv[3:5]]
assert len(training) == len(tests) == 2
source = Path(__file__).with_name("src").joinpath("lib.fe").read_text()
anchors = sorted(training[0])
assert anchors == sorted(training[1])
for label, values in [("INV_ROWS", anchors)] + [
    (label, [math.ceil(price(training, n, name)) for n in anchors])
    for label, name in [("INV_DIRECT_NS", direct), ("INV_ROOMY_NS", batch)]
]:
    literal = source.split("const " + label + ":")[1].split("=", 1)[1].splitlines()[0]
    assert json.loads(literal) == values

assert set(tests[0]) == set(tests[1]) and not set(tests[0]).intersection(anchors)
print("rows selected direct_us batch_us selected_us direct_host_ms batch_host_ms")
for n in sorted(tests[0]):
    a, b = next((a, b) for a, b in zip(anchors, anchors[1:]) if a < n < b)
    def predict(name):
        return ((b-n)*math.ceil(price(training, a, name))
                + (n-a)*math.ceil(price(training, b, name)))

    choice = min([direct, batch], key=predict)
    assert all(r["kernel"] == choice for run in tests for r in run[n][adaptive])
    print(n, choice, *(round(price(tests, n, k)/1000, 3) for k in (direct, batch, adaptive)),
          *(round(statistics.median(r["ms"] for t in tests for r in t[n][k][1:]), 3)
            for k in (direct, batch)))
