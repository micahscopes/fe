"""Match snapshot captures to emitted shaders and compare complete transforms."""
import json
import re
from pathlib import Path
from statistics import median
import subprocess
import sys


def report(directory, forward, reverse, mode=None):
    assert mode in (None, "calibration")
    tool = Path(__file__).with_name("time-prefix.mjs")
    hashes = json.loads(subprocess.check_output(["node", tool, directory, "forward", "hashes"]))
    control = "cached4@joint@exposed"
    profiles = {control: [1, 7, 1, 7]}
    profiles.update({f"radix4@1@prefix{k}@exposed": [k, 16-k] for k in (6, 8, 10)})
    device = None
    for file, order in [(forward, "forward"), (reverse, "reverse")]:
        run = json.loads(Path(file).read_text())
        assert run["order"] == order and run["hashes"] == hashes
        assert run["resident"] and run["n"] == 65536
        adapter = (run["vendor"], run["architecture"])
        assert device is None or device == adapter
        device = adapter
        names = list(profiles)
        if order == "reverse":
            names.reverse()
        assert list(run["setup"]) == names
        assert len(run["samples"]) == 37*len(names)
        times = {k: [] for k in names}
        for name, widths in profiles.items():
            setup = run["setup"][name]
            assert setup["steps"] == widths and setup["checkedPublishedWords"] == 65536
            if name != control:
                assert setup["threads"] == [256, 256]
        for i, row in enumerate(run["samples"]):
            r, j = divmod(i, len(names))
            name = names[(r+j) % len(names)]
            assert (row["name"], row["round"], row["index"]) == (name, r, r % 3)
            assert len(row["passNs"]) == len(profiles[name]) and min(row["passNs"]) > 0
            assert sum(row["passNs"]) == row["ns"] <= row["spanNs"] and row["ms"] > 0
            if r:
                times[name].append((row["ns"]/1000, row["spanNs"]/1000, row["ms"]))
        if mode == "calibration" and order == "forward":
            assert adapter == ("amd", "rdna-3")
            source = (tool.parent / "src/lib.fe").read_text()
            prices, = re.findall(r"const PREFIX_NS: \[u32;4\] = \[([0-9,]+)\]", source)
            for key, cost in zip(names[1:]+[control], map(int, prices.split(",")), strict=True):
                samples = [r["ns"] for r in run["samples"] if r["round"] and r["name"] == key]
                assert len(samples) == 36 and abs(median(samples)-cost) <= 0.5
        print(*adapter, order, "GPU us, span us, wall ms, paired GPU speedup over control")
        for name in profiles:
            ratio = median(a[0]/b[0] for a, b in zip(times[control], times[name], strict=True))
            print(name, *(round(median(x), 3) for x in zip(*times[name])), round(ratio, 3))


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Enable assertions")
    report(*sys.argv[1:])
