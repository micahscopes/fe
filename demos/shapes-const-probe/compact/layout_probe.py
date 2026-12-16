"""Native diagnostics around the emitted Fe function. Use resident trace-native."""
from pathlib import Path
import re
import sys

src, dst = map(Path, sys.argv[1:3])
variant = sys.argv[3]
assert variant in ("linear8", "striped8", "subgroup", "paired")
assert src.resolve() != dst.resolve()
dst.mkdir(exist_ok=True)
for name in ["mixed22", "b65536", "cached", "cached22"]:
    text = (src / (name + ".wgsl")).read_text()
    if name.startswith("cached"):
        stride = 32768 if name == "cached22" else 512
        head, body = text.split("var<workgroup> scratch:")
        if variant.endswith("8"):
            # Same eight independent tiles per workgroup. Only the
            # assignment of physical invocations to logical slots differs.
            mapping = ("let tile = local % 8u; let lane = local / 8u;"
                       if variant == "striped8" else
                       "let tile = local / 64u; let lane = local % 64u;")
            body = body.replace("array<u32, 128>", "array<u32, 1024>")
            body = body.replace("failed: atomic<u32>", "failed: array<atomic<u32>, 8>")
            body = body.replace("&failed", "&failed[tile]").replace("scratch[", "scratch[128u * tile + ")
            body = body.replace("workgroup_size(64)", "workgroup_size(512)")
            body = body.replace("group_id.x", "(group_id.x * 8u + tile)")
            body = body.replace("group_count.x", "(group_count.x * 8u)")
            body = body.replace("index) lane: u32) {", "index) local: u32) {\n  " + mapping)
            text = head + "var<workgroup> scratch:" + body
        else:
            kernel = re.search(r"ports = (\w+)\(digit_pos", body)[1]
            main = body[body.index("@compute"):body.index("  var live")]
            main = main.replace("workgroup_size(64)", "workgroup_size(32)")
            main = main.replace("local_invocation_index) lane: u32", "subgroup_invocation_id) lane: u32, @builtin(subgroup_size) width: u32")
            main = main.replace("if group_count.y", "if width != 32u || group_count.y")
            # Each invocation owns lane i and lane i+32. The fallback
            # writes the identical four ports to shared memory.
            shared = variant == "paired"
            text = head + ("var<workgroup> scratch: array<u32, 128>;\n" if shared else """
fn fetch_word(lo: array<u32,4>, hi: array<u32,4>, word: u32) -> u32 {
    let owner = (word >> 1u) & 31u;
    let x = select(subgroupShuffle(lo[0], owner), subgroupShuffle(lo[1], owner), (word & 1u) != 0u);
    let y = select(subgroupShuffle(hi[0], owner), subgroupShuffle(hi[1], owner), (word & 1u) != 0u);
    return select(x, y, word >= 64u);
}
""") + main + """
  var c = tile_in[base + 32u * STRIDE];
  var d = tile_in[base + 96u * STRIDE];
  var live = true;
  for (var phase = 0u; phase < 7u; phase++) {
    var lo: array<u32, 4>;
    var hi: array<u32, 4>;
    if live {
      lo = KERNEL(digit_pos, group_id.x, phase, lane, a, b);
      if fault == 0u { hi = KERNEL(digit_pos, group_id.x, phase, lane+32u, c, d); }
      if lo[2]>=128u || lo[3]>=128u || hi[2]>=128u || hi[3]>=128u { fault = 50u; }
      if fault != 0u { atomicStore(&status.code, fault); }
    }
    let ok = subgroupAll(fault == 0u);
    live = live && ok;
""".replace("STRIDE", str(stride)+"u").replace("KERNEL", kernel)
            text += """
    scratch[2u*lane] = lo[0]; scratch[2u*lane+1u] = lo[1];
    scratch[2u*lane+64u] = hi[0]; scratch[2u*lane+65u] = hi[1];
    workgroupBarrier();
    a = scratch[lo[2]&127u]; b = scratch[lo[3]&127u];
    c = scratch[hi[2]&127u]; d = scratch[hi[3]&127u];
    workgroupBarrier();
""" if shared else """
    a = fetch_word(lo, hi, lo[2]); b = fetch_word(lo, hi, lo[3]);
    c = fetch_word(lo, hi, hi[2]); d = fetch_word(lo, hi, hi[3]);
"""
            text += """
  }
  if live {
    tile_out[tile_dest] = a;
    tile_out[tile_dest + (64u << digit_pos)] = b;
    tile_out[tile_dest + (32u << digit_pos)] = c;
    tile_out[tile_dest + (96u << digit_pos)] = d;
  }
}
"""
    (dst / (name + ".wgsl")).write_text(text)
