"""Independently enumerate both placement profiles and check browser receipts."""
import ast
import json
from pathlib import Path
from statistics import median
import sys


def covers(prices, wide, start=0):
    if start == 16:
        yield 0, ()
        return
    for width, cost in zip((1, 2, wide), prices[start], strict=True):
        if width == 7:
            cost = 100000  # Deliberately optimistic trial price, in ns.
        if not cost or start + width > 16:
            continue
        for tail, path in covers(prices, wide, start + width):
            yield cost + (23642 if path else 0) + tail, (width,) + path


def report(path):
    src = Path(__file__).with_name("src").joinpath("lib.fe").read_text()
    prices = ast.literal_eval(src.split("const INTERVALS:", 1)[1].split("=", 1)[1].split("\n]", 1)[0] + "]")
    receipt = json.loads(Path(path).read_text())
    assert receipt["n"] == 65536 and receipt["resident"]
    print(receipt["vendor"], receipt["architecture"])
    for name, setup in receipt["setup"].items():
        wide = 7 if name.startswith("digit@") else 4
        visible = name.endswith("@exposed")
        if visible:
            assert setup["checkedPublishedWords"] == 65536
        candidates = [(ns, seq) for ns, seq in covers(prices, wide) if not visible or seq[0] == 1]
        _, best = min(candidates)
        assert tuple(setup["steps"]) == best, (name, best, setup)
        trials = [s for s in receipt["samples"] if s["name"] == name and s["round"]]
        assert trials
        for s in trials:
            assert len(s["passNs"]) == len(best) and sum(s["passNs"]) == s["ns"]
            assert 0 < s["ns"] <= s["spanNs"]
        print(name, len(candidates), "legal covers", best, len(trials), "samples")
        print("median ms (dispatch sum, GPU span, host round trip)",
              *(round(median(s[key] for s in trials) / scale, 6)
                for key, scale in [("ns", 1e6), ("spanNs", 1e6), ("ms", 1)]))
        print("pass medians in us", [median(t)/1000 for t in zip(*(s["passNs"] for s in trials))])


if __name__ == "__main__":
    report(sys.argv[1])
