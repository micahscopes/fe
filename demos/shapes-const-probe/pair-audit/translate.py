"""Translate only the pinned optimized butterfly. Preserve GIR exchange checks."""
import hashlib
import re
import sys
from pathlib import Path

ir = Path(sys.argv[1]).read_bytes()
if hashlib.sha256(ir).hexdigest() != "41b6bb7c03bcb93c5b734efd4762a05daec28d7b360b87212c441629f26d67e4":
    raise ValueError("review control flow and packing before changing the pin")
blocks = dict(re.findall(r'block(\d+):\n(.*?)(?=\n\n|\n})', ir.decode(), re.S))
ops = dict(add='+', sub='-', mul='*', umod='%', eq='==', lt='<',
           shl='<<', shr='>>')
ops.update({'and': '&', 'or': '|'})
code = ['let v0 = left;', 'let v1 = right;', 'let v2 = alpha;', 'let v3 = beta;']
bools = set()


def emit(block):
    for row in blocks[block].strip().splitlines():
        if ' = ' not in row or ' = phi ' in row or '.i64' in row:
            continue
        lhs, rhs = row.strip(' ;').split(' = ')
        names = re.findall(r'(v\d+)\.i', lhs)
        op, a, *rest = rhs.replace('.i32', 'u').split()
        if op == 'usubo':
            code.append(f'let {names[0]} = {a} - {rest[0]};')
            code.append(f'let {names[1]} = {a} < {rest[0]};')
            continue
        if op == 'is_zero':
            expr = f'!{a}' if a in bools else f'{a} == 0u'
        elif op == 'zext':
            expr = f'select(0u, 1u, {a})'
        elif op == 'select':
            expr = f'select({rest[1]}, {rest[0]}, {a})'
        else:
            b, = rest
            if op in ('shr', 'shl'):
                a, b = b, a
            expr = f'{a} {ops[op]} {b}'
        if lhs.endswith('.i1'):
            bools.add(names[0])
        code.append(f'let {names[0]} = {expr};')


# Each diamond bypasses multiplication for one, then conditionally subtracts P.
for entry, body, phi, initial, identity, diff, borrow, raw in [
    (0, 31, 120, 69, 71, 175, 176, 117),
    (35, 38, 166, 122, 123, 177, 178, 163),
]:
    emit(str(entry))
    code.append(f'var v{phi} = v{initial};')
    code.append(f'if !v{identity} {{')
    emit(str(body))
    code.append(f'v{phi} = select(v{diff}, v{raw}, v{borrow});')
    code.append('}')
emit('42')
code.append('return array<u32, 4>(v179, v180, v5, v10);')
for begin in (0, 9):
    path = Path(sys.argv[2]) / f'placed-4-{begin}.wgsl'
    src = path.with_name(f'selected-expanded-4-{begin}.wgsl').read_text()
    head = src.index('\n', src.index('fn weighted_pair('))
    end = src.index('\n}', head)
    checks = src[src.index('  var v5:', src.index('fn exchange_pair(')):
                 src.index('  v15 = residue(add(', src.index('fn exchange_pair('))]
    path.write_text(src[:head+1] + checks + '\n'.join(code) + src[end:])
