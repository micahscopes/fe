"""Compare exact residue reductions on the same Fe-generated inputs."""
from pathlib import Path
import sys

root = Path(sys.argv[1])
for suffix, layout in [('', 'shared'), ('Fast', 'direct8')]:
    for variant in ['base', 'subtract']:
        dest = root / ('rem-' + variant + suffix)
        dest.mkdir(exist_ok=True)
        hits = 0
        for path in (root / ('rx-' + layout)).glob('*.wgsl'):
            code = path.read_text()
            if variant == 'subtract' and path.stem in ('placed-4-0', 'placed-4-9'):
                target = 'word % 2013265921u'
                assert code.count(target) == 1
                # WGSL unsigned subtraction wraps on unselected arms.
                code = code.replace(target,
                    'select(select(word, word - 2013265921u, word >= 2013265921u), '
                    'word - 4026531842u, word >= 4026531842u)')
                hits += 1
            (dest / path.name).write_text(code)
        assert hits == (2 if variant == 'subtract' else 0)
