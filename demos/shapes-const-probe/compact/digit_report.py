"""Independently enumerate both placement profiles and check browser receipts."""
import ast
import json
from pathlib import Path
from statistics import median
import sys


def calibrate(folder):
    samples = [[] for _ in range(10)]
    for offset in (0, 5):
        receipt = json.loads((folder / f"cal7-{offset}.json").read_text())
        assert receipt["n"] == 65536 and receipt["resident"]
        for trial in receipt["samples"]:
            if not trial["round"]:
                continue
            seq = trial["name"].split("cached@s")[1]
            start = seq.index("7")
            assert seq == "1"*start + "7" + "1"*(9-start)
            assert len(trial["passNs"]) == 10 and sum(trial["passNs"]) == trial["ns"]
            samples[start].append(trial["passNs"][start])
    assert all(len(row) == 15 and min(row) > 0 for row in samples)
    return [median(row) for row in samples]


def covers(prices, seven, start=0):
    if start == 16:
        yield 0, ()
        return
    # Enumerate even the dominated four-layer option pruned by Fe.
    options = list(zip((1, 2, 4), prices[start], strict=True))
    if start < len(seven):
        options.append((7, seven[start]))
    for width, cost in options:
        if not cost or start + width > 16:
            continue
        for tail, path in covers(prices, seven, start + width):
            yield cost + (23642 if path else 0) + tail, (width,) + path


def report(path):
    src = Path(__file__).with_name("src").joinpath("lib.fe").read_text()
    prices = ast.literal_eval(src.split("const INTERVALS:", 1)[1].split("=", 1)[1].split("\n]", 1)[0] + "]")
    seven = ast.literal_eval(src.split("const SEVEN:", 1)[1].split("=", 1)[1].split("\n]", 1)[0] + "]")
    if len(sys.argv) > 2:
        assert calibrate(Path(sys.argv[2])) == seven
    receipt = json.loads(Path(path).read_text())
    assert receipt["n"] == 65536 and receipt["resident"]
    print(receipt["vendor"], receipt["architecture"])
    for name, setup in receipt["setup"].items():
        profile = seven if name.startswith(("digit@", "cached@")) else []
        visible = name.endswith("@exposed")
        if visible:
            assert setup["checkedPublishedWords"] == 65536
        candidates = [(ns, seq) for ns, seq in covers(prices, profile) if not visible or seq[0] == 1]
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


    if {"cached@measured", "b65536@measured"} <= receipt["setup"].keys():
        def samples(name):
            rows = [s for s in receipt["samples"] if s["name"] == name and s["round"]]
            by_round = {s["round"]: s for s in rows}
            assert len(by_round) == len(rows)
            return by_round

        cached, baseline = samples("cached@measured"), samples("b65536@measured")
        assert cached.keys() == baseline.keys()
        assert all(cached[r]["index"] == baseline[r]["index"] for r in cached)
        for key in ("ns", "spanNs", "ms"):
            ratios = [cached[r][key] / baseline[r][key] for r in cached]
            print(key, "paired median ratio", round(median(ratios), 5),
                  "cached wins", sum(r < 1 for r in ratios), "of", len(ratios))


if __name__ == "__main__":
    report(sys.argv[1])
