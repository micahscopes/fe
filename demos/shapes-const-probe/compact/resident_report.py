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


def read(folder, name, paths):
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
        for shape, depth in [("b65536", 16), ("mixed22", 22)]:
            line, = [line for line in err if line.startswith(shape + " CTFE ")]
            path = tuple(ast.literal_eval(line.split(" CTFE ")[1]))
            assert sum(path) == depth and set(path) <= {1, 2, 4, 7}
            if paths:
                assert path == paths[shape]
            elif depth == 22:
                assert path == min(covers(depth), key=lambda seq: (len(seq), seq))
            else:
                assert path == (7, 7, 2)  # Independently costed in digit_report.py.
            order = ["2", str(max(path))]
            if name.endswith("reverse"):
                order.reverse()
            assert [mode for key, mode in rows if key == shape] == order
            for mode in order:
                assert f"{shape} {mode} dense verified {1<<depth}" in err
    return device, rows


def report(folder, native=False):
    paths = {}
    if native:
        from native_costs import verify_fixture
        paths = verify_fixture(folder / "cost-rtx.log")
    prefix = "rtx-native" if native else "rtx-cooperative"
    devices = set()
    samples = defaultdict(list)
    for order in (prefix, prefix + "-reverse"):
        for name in (order, order + "-cuda"):
            device, rows = read(folder, name, paths)
            devices.add(device)
            for key, values in rows.items():
                samples[key].extend(values[1:])
    assert len(devices) == 1
    print(devices.pop(), "median GPU and host ms, 20 trials per row")
    for shape, n in [("b65536", "65536"), ("mixed22", "4194304")]:
        cuda = median(gpu for gpu, _ in samples[n, "NN"])
        label = str(max(paths[shape])) if native else "7"
        for key in [(shape, "2"), (shape, label), (n, "NN")]:
            assert len(samples[key]) == 20
            gpu, host = map(median, zip(*samples[key]))
            print(*key, f"{gpu:.6f} {host:.6f} {gpu/cuda:.2f}x CUDA GPU time")


def host_report(folder):
    print("shape label wait-mode median ms: GPU host encode submit readback")
    rows = defaultdict(list)
    devices = set()
    for mode in ("native", "native-reverse"):
        for wait in ("wait", "poll"):
            stem = f"host-{mode}-{wait}"
            lines = (folder / (stem + ".log")).read_text().splitlines()
            devices.add(lines.pop(0))
            times = {}
            for line in lines:
                shape, label, trial, gpu, host = line.split()
                times[shape, label, trial] = float(gpu), float(host)
            for line in (folder / (stem + ".err")).read_text().splitlines():
                if line.startswith("host "):
                    _, shape, label, trial, *parts = line.split()
                    gpu, host = times.pop((shape, label, trial))
                    parts = list(map(float, parts))
                    assert len(parts) == 3 and abs(sum(parts)-host) < 1e-6
                    rows[shape, label, wait].append((gpu, host, *parts))
            assert len(times) == 4 and all(key[-1] == "0" for key in times)
    assert len(devices) == 1 and len(rows) == 8
    for key, values in sorted(rows.items()):
        assert len(values) == 20
        print(*key, *(round(median(column), 6) for column in zip(*values)))


if __name__ == "__main__":
    if sys.argv[2:] == ["host"]:
        host_report(Path(sys.argv[1]))
    else:
        report(Path(sys.argv[1]), sys.argv[2:] == ["native"])
