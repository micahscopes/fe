"""Summarize the separate two-event intervals at the placement boundary."""
from pathlib import Path
from statistics import median
from sys import argv

if not __debug__:
    raise SystemExit('Assertions required')
names = [f'low-{r}-11+11' for r in (0, 1, 2, 3, 5, 11)]
if argv[2:] == ['--private']:
    names = [f'private-{n}-11+11' for n in range(6)]
elif argv[2:]:
    raise SystemExit('Expected LOG [--private]')
data = {name: [] for name in names}
lines = [s.split() for s in Path(argv[1]).read_text().splitlines() if s.startswith('pass ')]
assert len(lines) == 36 * len(names)
for pos, (_, name, index, first, second) in enumerate(lines):
    r, j = divmod(pos, len(names))
    delta = (j + 1) // 2 if j % 2 else -(j // 2)
    assert name == names[(r + 3 + delta) % len(names)] and int(index) == r
    assert min(float(first), float(second)) > 0
    data[name].append((float(first), float(second)))
print('device microseconds, median of 36 samples per pass')
for name, rows in data.items():
    print(name, *(f'{median(col):.3f}' for col in zip(*rows)))
