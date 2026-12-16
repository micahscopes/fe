"""Replay emitted register exchanges over formal root exponents, without GPU arithmetic."""
from pathlib import Path
import re
import sys


def verify(source, tiles, depth=8, start=None, snapshot=False):
    size = 1 << depth
    columns = 65536 // size
    lanes = size // 4
    count = depth // 2
    kernel = {6: 'short', 8: 'register', 10: 'long'}[depth]
    kernel = {6: 'short_snapshot', 8: 'square_snapshot', 10: 'long_snapshot'}[depth] if snapshot else kernel+'_round'
    main = source.split('fn main(')[1]
    assert f'array<u32, {2*size*tiles}>;' in source
    assert f'let tile_index = physical_lane % {tiles}u;' in main
    assert f'let lane = physical_lane / {tiles}u;' in main
    assert f'let column = group_id.x * {tiles}u + tile_index;' in main
    assert f'let base = tile_index * {size}u;' in main
    if start is not None:
        assert f'var live = digit_pos == {start}u;' in main
    assert f'group_count.x != {columns//tiles}u' in main
    assert f'@workgroup_size({lanes*tiles})' in source
    if snapshot:
        assert start == 0
        assert '@binding(3) var<storage, read_write> tile_snapshot' in source
        assert 'arrayLength(&tile_snapshot) < 65536u' in main
        last = main.split('workgroupBarrier();')[-1]
        assert last.index('live && atomicLoad') < last.index('if live') < last.index('tile_snapshot[')
        stores = re.findall(
            r'tile_snapshot\[\(\(lane \+ (\d+)u\) \* (\d+)u \+ column\) \* (\d+)u \+ (\d+)u\]'
            r' = digit0\[(\d+)\];', last)
        assert len(stores) == main.count('tile_snapshot[') == 4
        owners = {}
        for offset, pitch, step, freq, port in stores:
            for col in range(columns):
                for lane in range(lanes):
                    address = ((lane + int(offset))*int(pitch)+col)*int(step)+int(freq)
                    pair, sign = divmod(int(port)-4, 2)
                    first = col + (lane + pair*lanes)*columns
                    assert address not in owners
                    owners[address] = (first, first+32768, sign)
        assert owners == {i: (i//2, i//2+32768, i%2) for i in range(65536)}
    else:
        assert 'tile_snapshot[' not in main
    # Each dictionary represents a sum of distinct inputs with a root
    # exponent modulo the local order. Repeated and missing terms are both errors.
    pages = {}
    rounds = main.split('workgroupBarrier();')
    assert len(rounds) == count+1
    for r, text in enumerate(rounds[:count]):
        calls = re.findall(rf'digit(\d) = {kernel}\(digit_pos, column, (\d)u, lane, (.*)\);', text)
        (dest, phase, args), = calls
        assert int(dest) == int(phase) == r
        pattern = (r'scratch\[base \+ lane \+ (\d+)u\]' if r else
                   rf'tile_in\[column \+ \(lane \+ (\d+)u\) \* {columns}u\]')
        reads = []
        for arg in args.split(', '):
            match = re.fullmatch(pattern, arg)
            assert match, arg
            reads.append(int(match[1]))
        assert len(reads) == 4
        stores = re.findall(
            r'scratch\[base \+ \(lane / (\d+)u\) \* (\d+)u \+ lane % (\d+)u \+ (\d+)u\]'
            r' = digit(\d)\[(\d)\];', text)
        assert len(stores) == (4 if r+1 < count else 0)
        before = pages
        pages = {}
        for lane in range(lanes):
            inputs = [before[lane+k] if r else {lane+k: 0} for k in reads]
            for port in range(4):
                # Independent DFT of the four branches at their combined
                # frequency. Use the full frequency instead of a separate
                # twist and local fourth root as in the Fe program.
                frequency = lane % (4**r) + port * (4**r)
                step = frequency * (size // (4**(r+1)))
                terms = {}
                for j, branch in enumerate(inputs):
                    assert terms.keys().isdisjoint(branch)
                    terms.update((i, (power + j*step) % size) for i, power in branch.items())
                if r+1 == count:
                    assert terms == {i: (frequency*i) % size for i in range(size)}
                    continue
                div, mul, mod, add, digit, slot = map(int, stores[port])
                assert (digit, slot) == (r, port)
                address = lane//div * mul + lane%mod + add
                assert address not in before and address not in pages
                pages[address] = terms
        if r+1 < count:
            base = (r % 2)*size*tiles
            assert set(pages) == set(range(base, base+size))
    for port in range(4):
        k = f'(lane + {lanes*port}u)'
        store = (f'tile_out[select({k} * {columns}u + column, column * {size}u + '
                 f'{k}, digit_pos == 0u)] = digit{count-1}[{port}];')
        assert rounds[count].count(store) == 1
    assert main.count('tile_out[') == 4
    # Recover the physical launch coordinates independently of the
    # coefficient propagation. Every input and output has one owner.
    if start is not None:
        loaded, stored = set(), set()
        for group in range(columns//tiles):
            for physical in range(lanes*tiles):
                col = group*tiles + physical % tiles
                lane = physical//tiles
                for port in range(4):
                    k = lane + port*lanes
                    loaded.add(col + k*columns)
                    stored.add(col*size + k if start == 0 else k*columns + col)
        assert loaded == stored == set(range(65536))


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

    for cut in (6, 8, 10):
        saved = (Path(directory) / f'snapshot_{cut}.wgsl').read_text()
        verify(saved, 1024 >> cut, cut, 0, True)
        for old, new in [('= digit0[4];', '= digit0[5];'),
                         ('* 2u + 1u] = digit0[5]', '* 2u + 0u] = digit0[5]'),
                         ('&tile_snapshot) < 65536u', '&tile_snapshot) < 65535u')]:
            assert old in saved
            try:
                verify(saved.replace(old, new, 1), 1024 >> cut, cut, 0, True)
            except AssertionError:
                continue
            raise ValueError(f'missed snapshot mutation at {old}')
        print(cut, 'snapshot, 65536 writers checked, three mutations rejected')
        for start in (0, cut):
            depth = cut if start == 0 else 16-cut
            tiles = 1024 >> depth
            source = (Path(directory) / f'axis_{cut}_{start}.wgsl').read_text()
            verify(source, tiles, depth, start)
            for old, new in [(f'var live = digit_pos == {start}u;', 'var live = true;'),
                             (f') * {65536 >> depth}u]', ') * 1u]'),
                             ('= digit1[1];', '= digit1[2];')]:
                assert old in source
                try:
                    verify(source.replace(old, new, 1), tiles, depth, start)
                except (AssertionError, KeyError):
                    continue
                raise ValueError(f'missed mutation at {old}')
            print(cut, start, 'axis', 1 << (2*depth), 'coefficients, three mutations rejected')


if __name__ == '__main__':
    if not __debug__:
        raise RuntimeError('Enable assertions')
    main(sys.argv[1])
