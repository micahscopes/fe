# Scheduling public hash chains

For the integrated v4 replay, start with [the preview guide](PREVIEW.md).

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

## Observing a chain without changing its endpoint

For fixed public labels and seed, a step has type (index, digest) →
digest. Keccak rounds have the same form with a full 25-lane state.
Running a prefix of length a and resuming at its absolute end for b
more steps must equal the run of length a + b. The local index may
restart at zero only if the implementation adds the original offset.
Checkpoints.lean proves this law and both intermediate publications
for any total step. It includes a counterexample to resetting the index.

A reader can request any interior position k. The checkpoint example
requires exactly three nonempty passes. With equal work per step, Fe
minimizes the length of the longest pass. The first pass may end at k,
leaving two passes for the suffix, or the second may end there, leaving
two passes for the prefix. One of the two split pieces has at least
half the length of that side, rounded up. These two possibilities give
an independent lower bound. This objective limits work between cuts.
It does not predict elapsed time or minimize total traffic.

The search uses the same parallel_plan::frontier::covers as the NTT
snapshot and affine scan. For 24 rounds, the maximum width is twelve
and there are 88 legal triples. Native Fe compares every checkpoint
against the separate theta, rho, pi, chi and iota operations. The usual
unobserved permutation still runs in one loop. For 15 labelled chain
steps, the maximum width is seven and there are 28 triples. CTFE retains
a pair of boundaries for each of the fourteen possible requests.

The checkpoint shader takes the lower-tree header with one additional
word at index 9 containing k. The digests now start at word 10. Word 2
is the absolute step. Only zero and the two selected boundaries are legal
starts. The caller must associate each digest with the correct start,
label and seed. A valid index alone cannot establish that association.

To reproduce, set FE_SIGNING_EXPORT and FE_CHECKPOINT_EXPORT to absolute
paths ending in lower.wgsl and cuts.wgsl in the same existing directory.
Run the sphincs_permutation Cargo test above. From this directory run

```sh
node check/checkpoint-certificate.mjs "$out/cuts.plan" > "$out/Cuts.lean"
lean "$out/Cuts.lean"
node check/pack-checkpoints.mjs "$out" > "$out/checkpoints.js"
```

Lean checks the interpreter's fourteen pairs against the lower bound.
This certifies the abstract peak step count for those pairs. It does
not prove Fe lowering or cryptographic correctness. The browser probe
uses public synthetic rows on a hardware WebGPU adapter. It alternates
a single endpoint pass and three passes with intermediate readback copies.
The latter feed output to the next input with device copies. Each run
uses one submission. Every published digest array is checked against
Rust after timing. The two modes expose different amounts of data.

### Public fixture measurements

On Slab Chromium WebGPU, AMD RDNA 3, the two repeats each alternated
56 pairs after warmup. Each pair used 2,304 chains. The probe varies k
over all fourteen interior steps four times. These medians are from the
second run. Times exclude compilation and digest verification.

| Publication | Longest pass | Sum of passes | GPU span | Host through map |
|---|---:|---:|---:|---:|
| Endpoint only | 686 µs | 686 µs | 686 µs | 2.6 ms |
| Both cuts and endpoint | 280 µs | 703 µs | 753 µs | 2.7 ms |

The GPU span includes work between the first and last timestamp.
Shorter individual passes cost extra copies and elapsed time. The single
submission cannot be cancelled between passes. No complete signature
is assembled in this probe. Invalid checkpoint 0, checkpoint 15 and a
start outside the selected pair all raised a device fault and preserved
every output sentinel. The adapter uses the generated WebIDL methods
except for the timestamp query setup and resolution.

### Checkpoint indices on the GPU

The chain kernel reads the same checked table of Fe `usize` indices as
the CPU and calls `downcast_truncate` at the device boundary. The GPU
backend recognizes the resolved core method for supported primitive
integers. Other implementations retain their own conversion semantics.
Run `cargo test -p fe-gpu --test truncate --test sphincs_permutation`
with a Vulkan adapter to check lowering and the client. From the repository
root, `lean demos/shapes-const-probe/compact/Truncate.lean` checks the
bit identities used to eliminate the intermediate 256-bit word. The
proof covers the arithmetic model only.
