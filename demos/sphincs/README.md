# Scheduling public hash chains

This slice of the application examples from d35bf0fb48 exercises the same
`parallel_plan` ingot as the nested transform. The input is a rectangle of
independent chains. Within each chain the order of labelled Keccak calls
is observable. A cut after step k must pass the digest and resume at k
with the same label. Reordering rows is valid only if labels follow them.

`row_plan` returns the row count and successive steps together. A tile
of w rows and c columns costs header + w × c × stride bytes and a group
of g steps costs w × c × g permutations. The planner minimizes dispatches
then intermediate writes over aligned power-of-two tiles. For a fixed
width, increasing g never increases either cost, so only the largest
feasible g needs consideration. Both fields are zero on failure.

The examples use 36 columns and 15 steps. At 98,304 bytes and 70,000
permutations the top tree fits 128 rows per tile and the lower pair fits
all 64. Both finish a tile in one pass. These are resource bounds, not
device timing predictions.

Run from the repository root with a native-enabled Fe compiler and
llvmpipe selected for Vulkan.

```sh
fe test --backend native -O 0 ingots/parallel_plan
fe test --backend native -O 0 demos/sphincs/fe/permutation
fe test --backend native -O 0 demos/sphincs/fe/permutation_tests
fe test --backend native -O 0 demos/sphincs/fe/chains
cargo test --locked --profile test-release -p fe-gpu --test sphincs_permutation -- --nocapture
```

The native tests include an independent enumeration of all feasible
widths and step counts for a small rectangle. The GPU tests compare
public fixture outputs and untouched padding against an independent
implementation. They cover chain kernels only within the signature
workflow. They do not time full signing or verify an entire signature.

## Whole rectangles on WebGPU

Set FE_KEYGEN_EXPORT and FE_SIGNING_EXPORT to absolute paths ending in
`top.wgsl` and `lower.wgsl` in one existing directory for the Cargo test
above. It emits both shaders, their Fe plans, and independent Rust outputs.
Run `node demos/sphincs/check/pack-rows.mjs DIRECTORY top lower` and evaluate
the printed async function on a secure WebGPU page with timestamp queries.
Repeat with the names reversed. Every readback must match the SHA-256 digest
of the corresponding complete Rust output and have zero fault status.
Inputs are public byte patterns. Each chain executes all 15 steps.

Slab Chromium, AMD RDNA 3, medians of 12 samples after one warmup per case.
Each cell gives GPU pass time / host elapsed time in milliseconds.

| Case | Chains | Dispatches | Top first | Lower first |
|---|---:|---:|---:|---:|
| Top | 36,864 | 8 | 264.52 / 267.60 | 264.62 / 268.10 |
| Lower | 2,304 | 1 | 31.04 / 32.95 | 21.93 / 23.15 |

GPU time sums the compute passes. Host time includes uploads, clears,
encoding, submission and full mapped readback. Pipeline creation, fixture
construction and digest verification are outside both measurements.
Each tile has its own buffers within one submission, so the frame budget
limits individual bindings, not total memory. The lower case varied
substantially between runs. These measurements establish a baseline only.

## Generated inner schedule

The preceding table used the loop-based Fe implementation at 4dc90628ea.
The current version specializes the fixed grid inside each chain. Fe CTFE
computes all source, destination and neighbour coordinates. The generated
function fuses the column correction, rotation and permutation into a
single write per lane. The next phase reads a complete snapshot. The
24-round loop, 15-step chain and outer tile plan are unchanged. The native
round test compares both halves of every lane after each round against the
original operations. The GPU harness prepares generated items for both the
permutation and its dependent chain ingot.

Same hardware and procedure as above, milliseconds per full rectangle.

| Case | Generated, top first | Generated, lower first | Loop control rerun, top first |
|---|---:|---:|---:|
| Top | 7.751 / 11.4 | 7.748 / 11.8 | 264.710 / 268.7 |
| Lower | 0.686 / 2.7 | 0.686 / 3.1 | 31.074 / 33.2 |

The top shader grew from 17,866 to 47,277 bytes. Adding unroll attributes
alone to the fixed grid loops produced byte-identical WGSL to the original.
The measurements establish the combined effect of specialization and
fusion. They do not isolate register allocation or establish a speedup
for a complete signer. Compilation time is excluded.
