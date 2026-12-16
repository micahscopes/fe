"""Check paired native product traces. Report median GPU and host times."""
from pathlib import Path
from statistics import median
import sys

root = Path(sys.argv[1])
results = {}
planned = sys.argv[2:] == ["--fe"]
series = "feprod" if planned else "splitspv"
order = ["limbs", "fe"] if planned else ["limbs", "cooperative", "private", "extended"]
for i, mode in enumerate(order + order[::-1], 1):
    path = root / f"{series}-{i}-{mode}.log"
    err = path.with_suffix(".err").read_text().splitlines()
    assert "mixed22 CTFE [7, 2, 7, 2, 4]" in err
    assert "mixed22 Fe selected per pass [4, 4]" in err
    for width in (2, 7):
        assert f"mixed22 {width} dense verified 4194304" in err
    assert sum(x.startswith(f"validated {mode} ") for x in err) == 6
    stages = [line for line in err if line.startswith("cooperative=")]
    assert len(stages) == 6
    assert sum(x.startswith("cooperative=true") for x in stages) == 2
    if mode == "fe":
        assert "mixed22 Fe product mask 5" in err
        assert [x.endswith("extended=true") for x in stages] == [False, True, False, True, False, False]
    for line in stages:
        which = "cooperative" if line.startswith("cooperative=true") else "private"
        assert line.endswith("extended=true") == ((mode if mode != "fe" else "cooperative") in (which, "extended"))
    lines = path.read_text().splitlines()
    assert lines[0] == "NVIDIA GeForce RTX 5090"
    rows = [row.split() for row in lines if row.startswith("mixed22 7 ")]
    assert [int(row[2]) for row in rows] == list(range(11))
    if not planned and i <= 4:
        print(f"[17879, 36, {i-1}, {round(median(float(row[3]) for row in rows[1:])*1e6)}],")
    results.setdefault(mode, []).extend((1000*float(gpu), float(host))
                                        for _, _, _, gpu, host in rows[1:])
for mode, samples in results.items():
    gpu, host = zip(*samples)
    print(f"{mode:12} {median(gpu):8.3f} µs {median(host):7.3f} ms")
