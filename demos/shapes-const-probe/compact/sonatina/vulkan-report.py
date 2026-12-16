"""Check the portable replay logs before comparing medians in microseconds."""
from pathlib import Path
from statistics import median
from sys import argv
import json

root = Path(argv[1])
setup = json.loads((Path(__file__).resolve().parents[1] / "verification/orbit-trace.json").read_text())["setup"]


def lines(tag):
    return (root / f"sona-vulkan-{tag}.log").read_text().splitlines()


def cuda(tag):
    rows = [x.split() for x in lines(tag) if x.startswith("65536 NN ")]
    assert [int(x[2]) for x in rows] == list(range(11))
    return [(float(x[3])*1000, float(x[4])*1000) for x in rows[1:]]


def vk(tag):
    varied = tag == "varied" or tag.startswith(("pair-", "triple-"))
    if tag.endswith("-nv"):
        info, *rows = lines(tag)
        assert info.startswith("CUDA ")
    else:
        info, options, *rows = lines(tag)
        assert "backend: Vulkan" in info
        assert options == f"poll={str(tag!='wait').lower()} ones={str(not varied).lower()}"
    names = setup if tag == "varied" else ["axes@measured", "grid@measured"]
    values = {key: [] for key in names}
    checked = set()
    for line in rows:
        kind, key, a, b, c = line.split()
        if kind == "verified":
            layers = 16 if a == "trace" else len(setup[key]["steps"]) + int(key == "prefix@exposed")
            assert int(c) == layers * 65536
            assert (key, a, int(b)) not in checked
            checked.add((key, a, int(b)))
        else:
            assert kind == "ns" and len(values[key]) == int(a)
            values[key].append((int(b)/1000, int(c)/1000))
    assert checked == {(k, m, i) for k in names for m in ("trace", "scheduled") for i in range(3)}
    assert all(len(v) == (21 if varied else 10) for v in values.values())
    return values


def report(label, samples):
    gpu, host = map(median, zip(*samples))
    print(f"{label:30} {len(samples):3} {gpu:9.3f} {host:10.3f}")
    return gpu, host


print("variant                         n    gpu_us    host_us")
triple = "--three-way" in argv
if "--paired" in argv or triple:
    groups = {"sppark": [], "axes@measured": [], "grid@measured": []}
    if triple:
        groups = {"sppark": []}
    for i in range(1, 7 if triple else 5):
        tag = f"triple-{i}" if triple else f"pair-{i}"
        rows = [x.split() for x in lines(tag+"-cuda")]
        assert all(x[:2] == ["65536", "NN"] for x in rows)
        assert [int(x[2]) for x in rows] == list(range(-2, 22))
        timings = [(float(x[3])*1000, float(x[4])*1000) for x in rows[3:]]
        results = {"sppark": timings}
        for backend in (["vk", "nv"] if triple else ["vk"]):
            for name, values in vk(tag+"-"+backend).items():
                results[backend+" "+name if triple else name] = values
        for key, samples in results.items():
            report(f"{i} {key}", samples)
            groups.setdefault(key, []).extend(samples)
    for key, samples in groups.items():
        report("combined "+key, samples)
    raise SystemExit
ref = report("CUDA sppark NN", cuda("cuda1")+cuda("cuda2"))
first, last, wait = vk("poll1"), vk("poll2"), vk("wait")
for key in first:
    timings = report(key+" poll", first[key]+last[key])
    report(key+" wait", wait[key])
    print("Vulkan / CUDA", *(round(x/y, 3) for x,y in zip(timings,ref)))
for key, samples in vk("varied").items():
    report(key+" varied", samples)
