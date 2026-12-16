"""Independently enumerate both placement profiles and check browser receipts."""
import ast
import json
from pathlib import Path
from statistics import median
import sys

from layout_report import enumerate_paths, prices as calibration


def report(path):
    src = Path(__file__).with_name("src").joinpath("lib.fe").read_text()
    prices = ast.literal_eval(src.split("const INTERVALS:", 1)[1].split("=", 1)[1].split("\n]", 1)[0] + "]")
    layouts = ast.literal_eval(src.split("const TILE_COSTS:", 1)[1].split("=", 1)[1].split("\n]", 1)[0] + "]")
    gap = int(src.split("const BROWSER_GAP: u32 = ", 1)[1].splitlines()[0])
    if len(sys.argv) > 2:
        assert calibration(Path(sys.argv[2])) == (prices, layouts, gap)
    totals = [sum(min(enumerate_paths(prices,row,gap,v))[0] for v in (False,True)) for row in layouts]
    winner = totals.index(min(totals))
    print("layout costs", totals, "selected", 1 << winner)
    receipt = json.loads(Path(path).read_text())
    assert receipt["n"] == 65536 and receipt["resident"]
    print(receipt["vendor"], receipt["architecture"])
    for name, setup in receipt["setup"].items():
        layout = name.split("@")[0]
        if layout.startswith("cached"):
            assert layout == ("cached" if winner == 0 else f"cached{1 << winner}")
            profile = layouts[winner]
        elif layout == "digit":
            profile = layouts[winner]
        else:
            profile = [0] * 10
        visible = name.endswith("@exposed")
        if visible:
            assert setup["checkedPublishedWords"] == 65536
        candidates = list(enumerate_paths(prices, profile, gap, visible))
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


    selected = "cached@measured" if winner == 0 else f"cached{1 << winner}@measured"
    if {selected, "b65536@measured"} <= receipt["setup"].keys():
        def samples(name):
            rows = [s for s in receipt["samples"] if s["name"] == name and s["round"]]
            by_round = {s["round"]: s for s in rows}
            assert len(by_round) == len(rows)
            return by_round

        cached, baseline = samples(selected), samples("b65536@measured")
        assert cached.keys() == baseline.keys()
        assert all(cached[r]["index"] == baseline[r]["index"] for r in cached)
        for key in ("ns", "spanNs", "ms"):
            ratios = [cached[r][key] / baseline[r][key] for r in cached]
            print(key, "paired median ratio", round(median(ratios), 5),
                  "cached wins", sum(r < 1 for r in ratios), "of", len(ratios))


if __name__ == "__main__":
    report(sys.argv[1])
