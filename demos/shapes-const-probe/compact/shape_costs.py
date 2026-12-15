"""Generate measured inputs and independent exhaustive Fe test assertions."""
from native_costs import WIDTHS, collect, covers
from pathlib import Path
from statistics import median
import sys


def outgoing(lines, name):
    samples = {w: [] for w in WIDTHS}
    for line in lines:
        row = line.split()
        if row[:2] == ["sample", name]:
            _, start, width, _, gap = map(int, row[2:])
            if start:
                samples[previous].append(gap)
            previous = width
    return {w: round(median(values)) for w, values in samples.items()}


def fixture(lines):
    scores = []
    for tag in "BLR":
        name = tag.lower() + "65536"
        costs, _ = collect(lines, name, 16)
        gaps = outgoing(lines, name)
        print(f"const PRICE_{tag}: NativePlan = priced_outgoing<16>([")
        for i in range(16):
            print("    " + str([costs.get((i, w), 0) for w in WIDTHS]) + ",")
        print(f"], {[gaps[w] for w in WIDTHS]})")
        options = [(work + sum(gaps[w] for w in path[:-1]), path)
                   for work, path in covers(costs, 0, 16)]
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
