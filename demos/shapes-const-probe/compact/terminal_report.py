"""Validate ABBA terminal-product trials and report GPU µs and host ms."""
from pathlib import Path
from statistics import median
import sys

root = Path(sys.argv[1])
cuts = sys.argv[2:]
fingerprints = {}
for mode in cuts or ("trace-native", "native"):
    for policy, blocks in (("fe", (1, 4)), ("fe-terminal", (2, 3))):
        samples = []
        for block in blocks:
            series = "cuts" if cuts else "terminal"
            base = root / f"{series}-{mode}-{block}"
            err = base.with_suffix(".err").read_text()
            lines = base.with_suffix(".log").read_text().splitlines()
            assert lines[0] == "NVIDIA GeForce RTX 5090"
            for marker in ("Fe product mask 5", "CTFE [7, 2, 7, 2, 4]",
                           "Fe selected per pass [4, 4]", "2 dense verified 4194304",
                           "7 dense verified 4194304"):
                assert f"mixed22 {marker}" in err
            wide = policy == "fe-terminal"
            assert ("terminal probe mask 21" in err) == wide
            assert err.count(f"validated {policy} ") == 6
            assert err.count("cooperative=false extended=true") == int(wide)
            assert err.count("cooperative=true extended=true") == 2
            if cuts:
                assert f"mixed22 boundaries {mode}" in err.splitlines()
                modules = [line.split()[-1] for line in err.splitlines()
                           if line.startswith("module fnv1a ")]
                assert len(modules) == 6
                assert fingerprints.setdefault(policy, modules) == modules
                assert not any(line.startswith("sample ") for line in lines)
            rows = [(i, line.split()) for i, line in enumerate(lines)
                    if line.startswith("mixed22 7 ")]
            assert [int(r[2]) for _, r in rows] == list(range(11))
            for i, row in rows[1:]:
                passes = []
                if mode == "trace-native":
                    for line, start, width in zip(lines[i-5:i], (0, 7, 9, 16, 18),
                                                  (7, 2, 7, 2, 4), strict=True):
                        parts = line.split()
                        assert parts[:5] == ["sample", "mixed22", row[2], str(start), str(width)]
                        passes.append(int(parts[5]) / 1000)
                samples.append([float(row[3])*1000, float(row[4]), *passes])
        print(mode, policy, *(round(median(xs), 4) for xs in zip(*samples)))
if cuts:
    assert fingerprints["fe"][:-1] == fingerprints["fe-terminal"][:-1]
    assert fingerprints["fe"][-1] != fingerprints["fe-terminal"][-1]
