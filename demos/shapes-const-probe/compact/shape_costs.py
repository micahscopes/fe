"""Generate measured inputs and independent exhaustive Fe test assertions."""
from native_costs import WIDTHS, collect, covers
from pathlib import Path
import sys


def fixture(lines):
    scores = []
    for tag in "BLR":
        costs, gap = collect(lines, tag.lower() + "65536", 16)
        print(f"const PRICE_{tag}: NativePlan = priced_native<16>([")
        for i in range(16):
            print("    " + str([costs.get((i, w), 0) for w in WIDTHS]) + ",")
        print(f"], {gap})")
        options = list(covers(costs, gap, 16))
        score = min(p for p, _ in options)
        scores.append(score)
        print(f"static_assert(PRICE_{tag}.work == {score})")
        paths = [sum(w << (3*i) for i, w in enumerate(path))
                 for p, path in options if p == score]
        print("static_assert(" + " || ".join(
            f"PRICE_{tag}.word == {word}" for word in paths) + ")")
    print(f"static_assert(WINNER.tree == {scores.index(min(scores))})")


if __name__ == "__main__":
    fixture(Path(sys.argv[1]).read_text().splitlines())
