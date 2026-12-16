"""Paired edge placements on the 4M shared-auto kernels. Diagnostic only."""
from pathlib import Path
import sys

src, dst = map(Path, sys.argv[1:3])
assert src.resolve() != dst.resolve()
dst.mkdir(exist_ok=True)
# Swap equal, disjoint bit fields. Keep the tile number in the low
# two bits when exposing the next lane bits for the second tile.
choices = {
    "first": (7, 0, 7, 2),
    "read": (9, 2, 15, 1),
    "write": (16, 2, 9, 1),
    "read3": (9, 2, 15, 3),
    "write3": (16, 2, 9, 3),
}
edges = [choices[key] for key in sys.argv[3:]]
assert len(set(x[0] for x in edges)) == len(edges)
for name in ["mixed22", "striped4", "shared22", "shared_tile4"]:
    text = (src / (name + ".wgsl")).read_text()
    if name.startswith("shared") and edges:
        tile = name == "shared_tile4"
        def replace(before, after):
            global text
            assert text.count(before) == 1, before
            text = text.replace(before, after)
        for direction in ["read", "write"]:
            def applies(layer):
                if tile:
                    return "digit_pos == %du" % (layer if direction == "read" else layer-7)
                # Include the width-two reference path ending at 16.
                if direction == "read":
                    return f"buf3[0] == {layer}u"
                return f"(buf3[0] == {layer-2}u && buf3[1] == 4u)"
            fn = "place_" + direction
            body = [f"fn {fn}(addr:u32, digit_pos:u32) -> u32 {{"]
            for layer, a, b, count in edges:
                assert a+count <= b and b+count <= 22
                body += [f"  if {applies(layer)} {{",
                         f"    let t = ((addr >> {a}u) ^ (addr >> {b}u)) & {(1<<count)-1}u;",
                         f"    return addr ^ (t << {a}u) ^ (t << {b}u);", "  }"]
            text += "\n".join(body + ["  return addr;", "}", ""])
            if tile:
                buf, addresses = (("tile_in", ["base", "base + 64u * 32768u"])
                                  if direction == "read" else
                                  ("tile_out", ["tile_dest", "tile_dest + (64u << digit_pos)"]))
                for addr in addresses:
                    replace(f"{buf}[{addr}]", f"{buf}[{fn}({addr}, digit_pos)]")
            else:
                buf = "buf0" if direction == "read" else "buf1"
                replace(f"{buf}[index]", f"{buf}[{fn}(index, 0u)]")
    (dst / (name + ".wgsl")).write_text(text)
    if name not in ("shared22", "shared_tile4"):
        continue
    # The dispatch ABI remains live. Check the specialization against
    # its actual header before executing the literal-position variant.
    for start, width in [(0, 7), (7, 2), (9, 7), (16, 2), (18, 4)]:
        if (width == 7) != (name == "shared_tile4"):
            continue
        if width == 7:
            case = text.replace("let digit_pos = tile_header[0];",
                                f"let digit_pos = {start}u;")
            case = case.replace("if group_count.x !=",
                                f"if tile_header[0] != {start}u || group_count.x !=")
            assert f"tile_header[0] != {start}u" in case
        else:
            case = text.replace("  execute_pass(array<Layer, 22>",
                                f"  if v5 != {start}u || v8 != {1<<width}u {{ fault = 50u; return; }}\n  execute_pass(array<Layer, 22>")
            case = case.replace("r6, v5, v8, global_x()", f"r6, {start}u, {1<<width}u, global_x()")
            case = case.replace("buf3[0]", f"{start}u").replace("buf3[1]", f"{1<<width}u")
            assert f"r6, {start}u, {1<<width}u, global_x()" in case and f"if v5 != {start}u" in case
        (dst / f"edge-4-{start}-{width}.wgsl").write_text(case)
