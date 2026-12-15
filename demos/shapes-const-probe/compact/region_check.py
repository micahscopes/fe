"""Independent finite check of two consecutive binary layers and their fusion."""


def ports(n, start, lane):
    g = 1 << start
    index = (lane // g) * (2 * g) + lane % g
    return (lane, lane + n // 2), (index, index + g)


def inspect(n, start, *, alias=False, observe=False, swap=False, duplicate=False):
    """Return the first failed obligation or the valid lane footprints."""
    if n < 4 or n & (n - 1) or start < 0 or 4 << start > n:
        return 'extent'
    if observe:
        return 'escaping intermediate'
    stride = n // 4
    g = 1 << start
    owners = {}
    rows = []
    for i in range(stride):
        a = tuple(i + k * stride for k in range(4))
        # Symbolic provenance preserves both argument order and result port.
        local = {}
        for j in range(2):
            inputs, outputs = ports(n, start, i + j * stride)
            if inputs != (a[j], a[j + 2]):
                return 'input pair'
            for bit, s in enumerate(outputs):
                local[s] = (j, bit)
        c = []
        for bit in range(2):
            second = i // g * (2 * g) + i % g + bit * g
            inputs, outputs = ports(n, start + 1, second)
            if swap and i == 0:
                inputs = inputs[::-1]
            if tuple(local.get(s) for s in inputs) != ((0, bit), (1, bit)):
                return 'producer or operand order'
            c.extend(outputs)
        expected = tuple(i // g * 4 * g + k * g + i % g for k in range(4))
        if tuple(c) != tuple(expected[k] for k in (0, 2, 1, 3)):
            return 'output order'
        if duplicate and i == 1:
            c[0] = 0
        for s in c:
            if s in owners:
                return 'overlapping writes'
            owners[s] = i
        rows.append((a, tuple(sorted(local)), tuple(sorted(c))))
    if set(owners) != set(range(n)):
        return 'coverage'
    if alias and any(owners[s] != i for i, (a, _, _) in enumerate(rows) for s in a):
        return 'cross-lane alias'
    return rows


if __name__ == '__main__':
    for depth in (4, 8, 16):
        for start in range(depth - 1):
            rows = inspect(1 << depth, start)
            assert isinstance(rows, list), rows
            if (depth, start) == (4, 0):
                print(*rows, sep='\n')
    for key, reason in [('alias', 'cross-lane alias'), ('observe', 'escaping intermediate'),
                        ('swap', 'producer or operand order'), ('duplicate', 'overlapping writes')]:
        assert inspect(16, 0, **{key: True}) == reason
        print('rejected', reason)
    assert inspect(16, 3) == 'extent'
    print('25 legal intervals and 5 negative controls passed')
