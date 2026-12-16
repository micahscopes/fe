"""Reconstruct interval prices and exhaustively check shared-layout minima."""
from collections import defaultdict
from pathlib import Path
from statistics import median
import json
import sys

def prices(folder):
    times = defaultdict(list)
    gaps = []
    for offset in range(0, 11, 2):
        vendor, arch, samples = json.loads((folder / f"tilecal{offset}.json").read_text())
        assert (vendor, arch) == ("amd", "rdna-3")
        for name, spans, gap in samples:
            layout, path = name.split("@s")
            assert sum(map(int,path)) == 16 and gap >= 0
            start = 0
            gaps.append(gap / (len(path)-1))
            for w, ns in zip(map(int,path), spans, strict=True):
                assert ns > 0
                if w == 7 or layout == "private":
                    times[layout, start, w].append(ns)
                start += w
    def price(layout, start, w):
        if start+w > 16:
            return 0
        samples = times[layout, start, w]
        assert len(samples) >= 15
        return round(median(samples))
    regular = [[price("private", i, w) for w in (1,2,4)] for i in range(16)]
    tiles = [[price(layout, i, 7) for i in range(10)]
             for layout in ("cached", "cached2", "cached4")]
    return regular, tiles, round(median(gaps))

def enumerate_paths(regular, row, gap, visible, start=0):
    if start == 16:
        yield 0, ()
        return
    for w, ns in zip((1,2,4,7), regular[start]+[row[start] if start < 10 else 0], strict=True):
        if not ns or (visible and not start and w != 1):
            continue
        for cost, tail in enumerate_paths(regular,row,gap,visible,start+w):
            yield cost+ns+(gap if tail else 0), (w,)+tail

if __name__ == "__main__":
    regular, tiles, gap = prices(Path(sys.argv[1]))
    print(regular, tiles, gap)
    for idx, row in enumerate(tiles):
        plans = [min(enumerate_paths(regular,row,gap,visible)) for visible in (False,True)]
        print(2**idx,plans,sum(p[0] for p in plans))
