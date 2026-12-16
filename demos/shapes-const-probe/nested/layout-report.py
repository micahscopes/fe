"""Validate the paired time-layout.mjs runs and pool per-kernel medians."""
import json
import math
import re
import statistics
import sys
from pathlib import Path

NAMES = ("moving_ntt local_ntt table_ntt packed_ntt fixed_ntt "
         "moving_round packed_round fixed_round").split()


def check(run, order, kernels):
    if run["order"] != order or not 1 <= run["groups"] <= 8192:
        raise ValueError("bad order or group count")
    if [name for name, _ in run["shaders"]] != kernels or any(
        not re.fullmatch("[0-9a-f]{64}", h) for _, h in run["shaders"]
    ):
        raise ValueError("missing or malformed shader identity")
    expected = []
    for block in range(2 * len(kernels)):
        offset = block // 2
        names = kernels[offset:] + kernels[:offset]
        if bool(block % 2) != (order == "reverse"):
            names.reverse()
        expected.extend((block, name) for name in names)
    if [(b, n) for b, n, _, _ in run["samples"]] != expected:
        raise ValueError("incomplete or misordered block")
    for _, _, ns, ms in run["samples"]:
        if not (math.isfinite(ns) and math.isfinite(ms) and min(ns, ms) > 0):
            raise ValueError("invalid timing")


def report(forward, reverse):
    kernels = (["original_ntt", "shared_ntt", "moving_ntt", "local_ntt"]
               if len(forward["shaders"]) == 4 else NAMES)
    check(forward, "forward", kernels)
    check(reverse, "reverse", kernels)
    for field in ("vendor", "architecture", "groups", "shaders"):
        if forward[field] != reverse[field]:
            raise ValueError("mismatched " + field)
    print(forward["vendor"], forward["architecture"], forward["groups"], "groups")
    print("kernel          forward_us reverse_us pooled_us pooled_host_ms")
    for name in kernels:
        def values(run, field):
            return [row[field] for row in run["samples"] if row[1] == name]
        a, b = values(forward, 2), values(reverse, 2)
        ms = values(forward, 3) + values(reverse, 3)
        med = statistics.median
        print(f"{name:15} {med(a)/1000:10.3f} {med(b)/1000:10.3f} "
              f"{med(a+b)/1000:9.3f} {med(ms):14.3f}")


if __name__ == "__main__":
    report(*(json.loads(Path(arg).read_text()) for arg in sys.argv[1:]))
