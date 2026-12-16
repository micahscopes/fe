"""Compare equal schedules with one or two fences per exchange."""
from pathlib import Path
import sys

source, dest = map(Path, sys.argv[1:3])
mode = sys.argv[3]
assert mode in ("double", "fenced", "stripe", "xor")
dest.mkdir(exist_ok=True)
for path in source.glob("*.wgsl"):
    code = path.read_text()
    if path.stem in ("placed-4-0", "placed-4-9"):
        assert code.count("scratch[128u") == 4
        assert code.count("workgroupBarrier();") == 2
        if mode in ("stripe", "xor"):
            # The same permutation on both sides of each exchange.
            def address(slot, tile):
                return 4 * (slot if mode == "stripe" else slot ^ (slot >> 3)) + tile

            assert {address(i, t) for t in range(4) for i in range(128)} == set(range(512))
            for expr in ("2u * lane", "2u * lane + 1u", "ports[2]", "ports[3]"):
                slot = f"({expr})"
                if mode == "xor":
                    slot = f"({slot} ^ ({slot} >> 3u))"
                code = code.replace(f"scratch[128u * tile_index + {expr}]",
                                    f"scratch[4u * {slot} + tile_index]")
            assert code.count("scratch[4u") == 4
            (dest / path.name).write_text(code)
            continue
        # Previous reads finish before reuse two phases later. One fault
        # slot per phase prevents a fast lane from reporting a later fault
        # while another lane still checks this phase. Failure is sticky.
        code = code.replace("scratch: array<u32, 512>", "scratch: array<u32, 1024>")
        code = code.replace("scratch[128u", "scratch[(phase & 1u) * 512u + 128u")
        code = code.replace("failed: array<atomic<u32>, 4>", "failed: array<atomic<u32>, 28>")
        code = code.replace("  var live = true;", "  var result = 0u;\n  var live = true;")
        code = code.replace("live = atomicLoad(&failed[tile_index]) == 0u;",
                            "if live { result = atomicLoad(&failed[tile_index]); }\n    live = result == 0u;")
        code = code.replace("atomicStore(&status.code, atomicLoad(&failed[tile_index]));",
                            "atomicStore(&status.code, result);")
        code = code.replace("failed[tile_index]", "failed[4u * phase + tile_index]")
        if mode == "double":
            code = code.replace("    workgroupBarrier();\n  }", "  }")
            assert code.count("workgroupBarrier();") == 1
    (dest / path.name).write_text(code)
