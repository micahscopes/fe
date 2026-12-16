"""Diagnostic only. Elide unreachable overflow checks on two pinned kernels."""
from hashlib import sha256
from pathlib import Path
import re
import sys

root = Path(sys.argv[1])
for start, digest in [
    (0, "adb3723aa6268074d929b25a8f519a37c2f4499fbabf47f0a9e269760385f8f0"),
    (9, "18a83830e7a190f48217bdff5f1964fcdf83a507f1ca59279e8f23002dde86fb"),
]:
    file = f"placed-4-{start}.wgsl"
    src = (root / "gir" / file).read_bytes()
    if sha256(src).hexdigest() != digest:
        raise ValueError("review field bounds and call sites before changing the pin")
    for variant in ("redc", "sum", "field"):
        code = src.decode()
        for fn, count in (("redc", 2), ("add", 1), ("sub", 2)):
            if variant != "field" and (fn == "redc") != (variant == "redc"):
                continue
            a = code.index("fn " + fn + "(")
            b = code.index("\n}", a)
            body, n = re.subn(
                r"(?m)^ +if \w+ [<>] \w+ \{\n +fault = 17u;\n +return [^;]+;\n +\}\n",
                "", code[a:b])
            if n != count:
                raise ValueError(fn)
            code = code[:a] + body + code[b:]
        (root / variant / file).write_text(code)
