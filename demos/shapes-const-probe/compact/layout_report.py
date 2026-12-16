"""Reconstruct interval prices and exhaustively check shared-layout minima."""
from collections import defaultdict
from pathlib import Path
from statistics import median
import json
import sys

def prices(folder):
    times = defaultdict(list)
    gaps = []
    for offset in range(0, 11, 2):
        vendor, arch, samples = json.loads((folder / f"tilecal{offset}.json").read_text())
        assert (vendor, arch) == ("amd", "rdna-3")
        for name, spans, gap in samples:
            layout, path = name.split("@s")
            assert sum(map(int,path)) == 16 and gap >= 0
            start = 0
            gaps.append(gap / (len(path)-1))
            for w, ns in zip(map(int,path), spans, strict=True):
                assert ns > 0
                if w == 7 or layout == "private":
                    times[layout, start, w].append(ns)
                start += w
    def price(layout, start, w):
        if start+w > 16:
            return 0
        samples = times[layout, start, w]
        assert len(samples) >= 15
        return round(median(samples))
    regular = [[price("private", i, w) for w in (1,2,4)] for i in range(16)]
    tiles = [[price(layout, i, 7) for i in range(10)]
             for layout in ("cached", "cached2", "cached4")]
    return regular, tiles, round(median(gaps))

def enumerate_paths(regular, row, gap, visible, start=0):
    if start == 16:
        yield 0, ()
        return
    for w, ns in zip((1,2,4,7), regular[start]+[row[start] if start < 10 else 0], strict=True):
        if not ns or (visible and not start and w != 1):
            continue
        for cost, tail in enumerate_paths(regular,row,gap,visible,start+w):
            yield cost+ns+(gap if tail else 0), (w,)+tail


def check_witnesses(regular, tiles, gap, receipt):
    """Enumerate every cut and tile count, including dominated four-layer passes."""
    def paths(mask, visible, start):
        if start == 16:
            yield 0, ()
            return
        choices = [(w, 0, t) for w, t in zip((1, 2, 4), regular[start], strict=True)]
        if start <= 9:
            choices += [(7, 1 << i, row[start]) for i, row in enumerate(tiles) if mask & (1 << i)]
        for width, count, ns in choices:
            if not ns or (visible and start == 0 and width != 1):
                continue
            for work, rest in paths(mask, visible, start+width):
                yield work+ns+(gap if rest else 0), ((width, count),)+rest

    plans = receipt["plans"]
    if len(plans) == 6:
        profile = json.loads(Path(__file__).with_name("snapshot-profile.json").read_text())
        assert profile["hashes"] == {k: v for k, v in receipt["hashes"].items() if k != "wasm"}
        prices_by_key = {}
        for row in profile["rows"]:
            ns = row["spanNs"]
            assert len(ns) == 30 and min(ns) > 0
            prices_by_key[row["key"]] = int(median(ns) + 0.5)
        def key(path):
            return sum((width * 8 + count) << (6 * i) for i, (width, count) in enumerate(path))
        for mask, cap in [(1, 64), (3, 128), (7, 256)]:
            candidates = [(cost, path) for cost, path in paths(mask, True, 0) if len(path) == 4]
            if mask == 7:
                assert len(profile["rows"]) == 36
                assert set(prices_by_key) == {key(path) for _, path in candidates}
            for kind in ("model", "trained"):
                plan = plans[f"{kind}{cap}@exposed"]
                actual = tuple((s["width"], s["tiles"]) for s in plan["steps"])
                scored = [(cost if kind == "model" else prices_by_key[key(path)], path)
                          for cost, path in candidates]
                assert (plan["cost"], actual) in scored
                assert plan["cost"] == min(scored)[0]
        return
    if len(plans) == 36:
        # Include four-layer passes and every legal split, independently
        # of the Fe digit encoding and of the optimizer's dominance rule.
        expected = {(cost, path) for cost, path in paths(7, True, 0) if len(path) == 4}
        actual = set()
        for name, plan in plans.items():
            path = tuple((s["width"], s["tiles"]) for s in plan["steps"])
            assert name == "tiles" + ",".join(str(t) for _, t in path) + "@exposed"
            actual.add((plan["cost"], path))
        assert len(expected) == 36 and expected == actual
        print("Complete four-pass snapshot set", len(expected), "model minimum", min(expected))
        return
    assert len(plans) == 10
    for visible in (False, True):
        for mask in (1, 2, 3, 4, 7):
            name = f"mask{mask}@" + ("exposed" if visible else "measured")
            plan = plans[name]
            best = min(paths(mask, visible, 0))
            actual = tuple((s["width"], s["tiles"]) for s in plan["steps"])
            assert best == (plan["cost"], actual), (name, best, plan)
            print(name, best)


def summarize(receipt, run):
    """Check a whole replay before comparing spans. Exclude round zero."""
    assert run["hashes"] == receipt["hashes"]
    assert run["n"] == 65536 and run["resident"]
    plans = receipt["plans"]
    if len(plans) == 6:
        assert (run["vendor"], run["architecture"]) == ("amd", "rdna-3")
    assert set(run["setup"]) == set(plans)
    assert len(run["samples"]) == 31 * len(plans)
    for name, plan in plans.items():
        setup = run["setup"][name]
        assert setup["plan"] == plan
        if name.endswith("@exposed"):
            assert setup["checkedPublishedWords"] == run["n"]
        rows = [r for r in run["samples"] if r["name"] == name]
        assert [r["round"] for r in rows] == list(range(31))
        for r in rows:
            assert r["index"] == r["round"] % 3 and r["ms"] > 0
            assert len(r["passNs"]) == len(plan["steps"]) and min(r["passNs"]) > 0
            assert sum(r["passNs"]) == r["ns"] <= r["spanNs"]
        timed = rows[1:]
        print(name, "GPU sum ns", median(r["ns"] for r in timed),
              "span ns", median(r["spanNs"] for r in timed),
              "wall ms", round(median(r["ms"] for r in timed), 3))


def holdout(plans, train, test):
    """Select on run one only. Compare with reverse order on the same adapter."""
    for k in ("vendor", "architecture", "hashes"):
        assert train[k] == test[k]
    assert list(train["setup"]) == list(reversed(test["setup"]))
    def spans(run):
        rows = defaultdict(list)
        for r in run["samples"]:
            if r["round"]:
                rows[r["name"]].append(r["spanNs"])
        return {name: median(values) for name, values in rows.items()}
    calibration, held = spans(train), spans(test)
    for limit in (1, 2, 4):
        eligible = [k for k, plan in plans.items() if all(s["tiles"] <= limit for s in plan["steps"])]
        model = min(eligible, key=lambda k: plans[k]["cost"])
        measured = min(eligible, key=calibration.get)
        hindsight = min(eligible, key=held.get)
        print(limit * 64, "threads, held-out spans ns",
              "model", model, held[model], "trained", measured, held[measured],
              "hindsight", hindsight, held[hindsight])


if __name__ == "__main__":
    regular, tiles, gap = prices(Path(sys.argv[1]))
    print(regular, tiles, gap)
    for idx, row in enumerate(tiles):
        plans = [min(enumerate_paths(regular,row,gap,visible)) for visible in (False,True)]
        print(2**idx,plans,sum(p[0] for p in plans))
    if len(sys.argv) > 2:
        receipt = json.loads(Path(sys.argv[2]).read_text())
        check_witnesses(regular, tiles, gap, receipt)
        runs = []
        for sample in sys.argv[3:]:
            print(sample)
            runs.append(json.loads(Path(sample).read_text()))
            summarize(receipt, runs[-1])
        if len(receipt["plans"]) == 36 and len(runs) == 2:
            holdout(receipt["plans"], *runs)
