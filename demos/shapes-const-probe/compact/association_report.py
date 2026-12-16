"""Test a nonidentity phase price on two unseen associations, fixing pair fusion."""
from functools import cache
import json
from statistics import mean, median
import sys


def counts(shape, lanes=1, enumerate_slots=False, per_layer=False):
    # Independent tree recursion. Count all copies of a join with nonzero
    # local digits. A leaf has no twiddles. Element zero is the first layer.
    def visit(n, start=0):
        if n == 1:
            return []
        if shape.startswith("block"):
            index = int(shape[5:])
            width = 3 + index//2
            # The final block may be short. A partial subtree inside
            # a block keeps that block's inner association.
            left = width if n > width else 1 if index % 2 else n-1
        elif shape in ("zig", "zag"):
            left = 4 if n > 4 else {4: 1 if shape == "zig" else 3,
                                     3: 2 if shape == "zig" else 1, 2: 1}[n]
        else:
            left = {"l": n-1, "r": 1, "b": n//2}[shape]
        right = n-left
        count = (2**left-1)*(2**right-1)*2**(16-n)
        # For the second layer of a fused pair, the previous digit is
        # inserted below the remaining input bits. A lane-varying bit
        # inside either mask makes that digit nonzero in some lanes.
        k = start + left
        if enumerate_slots:
            count = 0
            # Reconstruct each fused invocation. It owns four input
            # positions and inserts one digit before its second layer.
            for group in range(0, 16384, lanes):
                for word in range(4):
                    for i in range(group, group + lanes):
                        if k % 2:
                            base = i + (word // 2)*16384
                            digit = 1 << (k-1)
                            slot = (base // digit * 2 + word % 2)*digit + base % digit
                        else:
                            slot = i + word*16384
                        u = (slot >> start) % (1 << left)
                        v = slot >> (16-right)
                        if u and v:
                            count += lanes
                            break
            return visit(left, start) + [count] + visit(right, start+left)
        varying = lanes.bit_length()-1
        low = min(k - k%2, varying)
        high = max(0, varying - (k - k%2))
        if start < low:
            count += (2**right-1)*2**(16-n)
        if 16-start-n < high:
            count += (2**left if start < low else 2**left-1)*2**(16-n)
        return visit(left, start) + [count] + visit(right, start+left)
    layers = [0] + visit(16)
    if per_layer:
        return layers
    return [sum(layers[i:i+2]) for i in range(0, 16, 2)]


TRAIN = ("b", "l", "r")
TEST = ("zig", "zag")
NAMES = TRAIN + TEST


def report(path, reverse, validate=False, trained=False):
    with open(path) as f:
        run = json.load(f)
    assert run["reverse"] is reverse and run["resident"] and run["n"] == 65536
    print(run["vendor"], run["architecture"], "reverse" if reverse else "forward")
    rows = {}
    print("tree   GPU us   span us   wall ms   median pair times (us)")
    names = NAMES + ("fit",) if validate else NAMES
    if trained:
        names += ("trained",)
    assert len(run["samples"]) == 31 * len(names)
    elapsed = {}
    for shape in names:
        samples = [s for s in run["samples"] if s["name"] == shape+"65536@s22222222"]
        assert [s["round"] for s in samples] == list(range(31))
        assert all(s["index"] == s["round"] % 3 and len(s["passNs"]) == 8
                   and sum(s["passNs"]) == s["ns"] <= s["spanNs"] for s in samples)
        warm = samples[1:]
        elapsed[shape] = [s["ns"] for s in warm]
        rows[shape] = [median(v)/1000 for v in zip(*(s["passNs"] for s in warm))]
        print(f'{shape:4}', *(f'{median(s[key] for s in warm)/unit:8.2f}'
              for key, unit in (("ns", 1000), ("spanNs", 1000), ("ms", 1))),
              "  ", *(f'{v:.2f}' for v in rows[shape]))

    if validate:
        target = names[-1]
        for shape in names[:-1]:
            diff = [(a-b)/1000 for a,b in zip(elapsed[target], elapsed[shape])]
            print(f'{target} minus {shape} paired median {median(diff):+.2f} us, faster {sum(d < 0 for d in diff)}/30')
        return run["vendor"], run["architecture"]

    # Withhold both hybrids. Estimate a common slope with one intercept per
    # position. Exclude pass zero, which has a separate private-pair lowering.
    for lanes in (1, 32, 64):
        print(f'{lanes} lanes')
        xs = {s: counts(s, lanes) for s in NAMES}
        passes = range(1, 8)
        def centered(data, s, j):
            return data[s][j] - mean(data[t][j] for t in TRAIN)
        points = [(centered(xs, s, j), centered(rows, s, j)) for s in TRAIN for j in passes]
        slope = sum(x*y for x, y in points)/sum(x*x for x, y in points)
        residuals = [(centered(xs, s, j), centered(rows, s, j)) for s in TEST for j in passes]
        print(f'fit {slope*1e6:.3f} ps/phase, held-out mean absolute error in us')
        for name, coeff in (("position only", 0), ("position + phases", slope)):
            print(name, round(mean(abs(y-coeff*x) for x, y in residuals), 3))
        for s in TEST:
            delta = sum(centered(rows, s, j) for j in passes)
            pred = slope * sum(centered(xs, s, j) for j in passes)
            print(f'{s} delta from training mean, predicted {pred:+.2f} us, actual {delta:+.2f} us')
    # Exploratory per-pair prices. The constant time for each position
    # cancels across shapes. An opening pair with a dedicated lowering
    # is measured separately and pays no per-phase price.
    prices = []
    for j in passes:
        x = [counts(t)[j] for t in TRAIN]
        y = [rows[t][j] for t in TRAIN]
        prices.append(sum((a-mean(x))*(b-mean(y)) for a,b in zip(x,y)) /
                      sum((a-mean(x))**2 for a in x))
    penalty = rows["r"][0] - mean(rows[t][0] for t in ("b", "l"))
    return (run["vendor"], run["architecture"]), [penalty] + prices


def calibrate_blocks(path, reverse):
    with open(path) as f:
        run = json.load(f)
    assert run["reverse"] is reverse and run["resident"] and run["n"] == 65536
    assert len(run["samples"]) == 200
    rows = []
    xs = []
    for i in range(8):
        shape = f"block{i}"
        samples = [s for s in run["samples"] if s["name"] == shape+"@s22222222"]
        assert [s["round"] for s in samples] == list(range(25))
        assert all(s["index"] == s["round"] % 3 and len(s["passNs"]) == 8
                   and sum(s["passNs"]) == s["ns"] <= s["spanNs"] for s in samples)
        rows.append([median(v)/1000 for v in zip(*(s["passNs"] for s in samples[1:]))])
        xs.append(counts(shape))
    penalty = mean(row[0] for row in rows[1::2]) - mean(row[0] for row in rows[::2])
    slopes = []
    for j in range(1, 8):
        x = [row[j] for row in xs]
        y = [row[j] for row in rows]
        slopes.append(sum((a-mean(x))*(b-mean(y)) for a,b in zip(x,y)) /
                      sum((a-mean(x))**2 for a in x))
    print("block medians us", [[round(t, 2) for t in r] for r in rows])
    return (run["vendor"], run["architecture"]), [penalty] + slopes


if __name__ == "__main__":
    blocks = sys.argv[1] == "--blocks"
    forward, backward, *checks = sys.argv[2 if blocks else 1:]
    calibrate = calibrate_blocks if blocks else report
    for shape in ([f"block{i}" for i in range(8)] if blocks else NAMES):
        for width in (1, 32, 64):
            assert counts(shape, width) == counts(shape, width, enumerate_slots=True)
    device, a = calibrate(forward, False)
    other, b = calibrate(backward, True)
    assert device == other

    rates = [max(0, round(round(mean(pair)*1e6, 6))) for pair in zip(a, b)]
    print("opening penalty ps", rates[0], "prices ps", [0, 0]+[p for p in rates[1:] for _ in range(2)])

    @cache
    def best(i, j):
        if i+1 == j:
            return 0, "x"
        def split(k):
            a, left = best(i, k)
            b, right = best(k, j)
            count = (2**(k-i)-1)*(2**(j-k)-1)*2**(16-(j-i))
            fee = rates[0] if k == 1 and j != 2 else 0
            return a+b+count*(0 if k == 1 else rates[k//2])+fee, f"({left}{right})"
        return min(map(split, range(i+1, j)), key=lambda x: x[0])

    print("independent optimum", best(0, 16))
    if checks:
        fwd, rev = checks
        for order, path in enumerate((fwd, rev)):
            observed = report(path, bool(order), validate=True, trained=blocks)
            assert observed == device
