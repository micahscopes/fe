"""Compare two order-reversed native runs with two upstream CUDA runs."""
import ast
from collections import defaultdict
from pathlib import Path
from statistics import median
import sys


def covers(depth):
    if depth == 0:
        yield ()
    for step in [1, 2, 7]:
        if step <= depth:
            for rest in covers(depth-step):
                yield (step,) + rest


def read(folder, name):
    log = (folder / (name + ".log")).read_text().splitlines()
    err = (folder / (name + ".err")).read_text().splitlines()
    cuda = name.endswith("-cuda")
    device = err[0].split(" CUDA")[0] if cuda else log.pop(0)
    rows = defaultdict(list)
    for line in log:
        shape, mode, trial, gpu, host = line.split()
        key = shape, mode
        assert int(trial) == len(rows[key])
        assert float(gpu) > 0 and float(host) > 0
        rows[key].append((float(gpu), float(host)))
    assert all(len(samples) == 11 for samples in rows.values())
    if not cuda:
        assert next(iter(rows))[1] == ("7" if name.endswith("reverse") else "2")
        for shape, depth in [("b65536", 16), ("mixed22", 22)]:
            line, = [line for line in err if line.startswith(shape + " CTFE ")]
            path = tuple(ast.literal_eval(line.split(" CTFE ")[1]))
            assert sum(path) == depth and set(path) <= {1, 2, 7}
            if depth == 22:
                assert path == min(covers(depth), key=lambda seq: (len(seq), seq))
            else:
                assert path == (7, 7, 2)  # Independently costed in digit_report.py.
            for mode in ("2", "7"):
                assert f"{shape} {mode} dense verified {1<<depth}" in err
    return device, rows


def report(folder):
    devices = set()
    samples = defaultdict(list)
    for order in ("rtx-cooperative", "rtx-cooperative-reverse"):
        for name in (order, order + "-cuda"):
            device, rows = read(folder, name)
            devices.add(device)
            for key, values in rows.items():
                samples[key].extend(values[1:])
    assert len(devices) == 1
    print(devices.pop(), "median GPU and host ms, 20 trials per row")
    for shape, n in [("b65536", "65536"), ("mixed22", "4194304")]:
        cuda = median(gpu for gpu, _ in samples[n, "NN"])
        for key in [(shape, "2"), (shape, "7"), (n, "NN")]:
            assert len(samples[key]) == 20
            gpu, host = map(median, zip(*samples[key]))
            print(*key, f"{gpu:.6f} {host:.6f} {gpu/cuda:.2f}x CUDA GPU time")


if __name__ == "__main__":
    report(Path(sys.argv[1]))
