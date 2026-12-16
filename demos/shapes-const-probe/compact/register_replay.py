"""Replay emitted register exchanges over formal root exponents, without GPU arithmetic."""
from pathlib import Path
import re
import sys


def verify(source, tiles):
    main = source.split('fn main(')[1]
    assert f'array<u32, {512*tiles}>;' in source
    assert f'let tile_index = physical_lane % {tiles}u;' in main
    assert f'let lane = physical_lane / {tiles}u;' in main
    assert f'let column = group_id.x * {tiles}u + tile_index;' in main
    assert 'let base = tile_index * 256u;' in main
    assert f'group_count.x != {256//tiles}u' in main
    assert f'@workgroup_size({64*tiles})' in source
    # Each dictionary represents a sum of distinct inputs with a root
    # exponent modulo 256. Repeated and missing terms are both errors.
    pages = {}
    rounds = main.split('workgroupBarrier();')
    assert len(rounds) == 5
    for r, text in enumerate(rounds[:4]):
        calls = re.findall(r'digit(\d) = register_round\(digit_pos, column, (\d)u, lane, (.*)\);', text)
        (dest, phase, args), = calls
        assert int(dest) == int(phase) == r
        pattern = (r'scratch\[base \+ lane \+ (\d+)u\]' if r else
                   r'tile_in\[column \+ \(lane \+ (\d+)u\) \* 256u\]')
        reads = [int(re.fullmatch(pattern, a)[1]) for a in args.split(', ')]
        assert len(reads) == 4
        stores = re.findall(
            r'scratch\[base \+ \(lane / (\d+)u\) \* (\d+)u \+ lane % (\d+)u \+ (\d+)u\]'
            r' = digit(\d)\[(\d)\];', text)
        assert len(stores) == (4 if r < 3 else 0)
        before = pages
        pages = {}
        for lane in range(64):
            inputs = [before[lane+k] if r else {lane+k: 0} for k in reads]
            for port in range(4):
                # Independent DFT of the four branches at their combined
                # frequency. Use the full frequency instead of a separate
                # twist and local fourth root as in the Fe program.
                frequency = lane % (4**r) + port * (4**r)
                step = frequency * (256 // (4**(r+1)))
                terms = {}
                for j, branch in enumerate(inputs):
                    assert terms.keys().isdisjoint(branch)
                    terms.update((i, (power + j*step) % 256) for i, power in branch.items())
                if r == 3:
                    assert terms == {i: (frequency*i) % 256 for i in range(256)}
                    continue
                div, mul, mod, add, digit, slot = map(int, stores[port])
                assert (digit, slot) == (r, port)
                address = lane//div * mul + lane%mod + add
                assert address not in before and address not in pages
                pages[address] = terms
        if r < 3:
            base = (r % 2)*256*tiles
            assert set(pages) == set(range(base, base+256))
    outputs = re.findall(
        r'tile_out\[select\(\(lane \+ (\d+)u\) \* 256u \+ column, column \* 256u \+ '
        r'\(lane \+ (\d+)u\), digit_pos == 0u\)\] = digit3\[(\d)\];', rounds[4])
    assert outputs == [(str(64*j), str(64*j), str(j)) for j in range(4)]


def main(directory):
    for tiles in (1, 2, 4):
        source = (Path(directory) / f'register_{tiles}.wgsl').read_text()
        verify(source, tiles)
        for old, new in [('lane + 128u) * 256u]', 'lane + 64u) * 256u]'),
                         ('= digit1[1];', '= digit1[2];'),
                         ('scratch[base + lane + 64u]', 'scratch[base + lane + 65u]'),
                         ('workgroupBarrier();', ''),
                         ('digit_pos == 0u)] = digit3', 'digit_pos == 8u)] = digit3')]:
            assert old in source
            try:
                verify(source.replace(old, new, 1), tiles)
            except (AssertionError, KeyError):
                continue
            raise ValueError(f'missed mutation at {old}')
        print(tiles, 'tiles, 65536 local coefficients checked, five mutations rejected')


if __name__ == '__main__':
    if not __debug__:
        raise RuntimeError('Enable assertions')
    main(sys.argv[1])
