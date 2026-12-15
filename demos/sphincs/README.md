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
fe test --backend native -O 0 demos/sphincs/fe/permutation_tests
fe test --backend native -O 0 demos/sphincs/fe/chains
cargo test --locked --profile test-release -p fe-gpu --test sphincs_permutation -- --nocapture
```

The native tests include an independent enumeration of all feasible
widths and step counts for a small rectangle. The GPU tests compare
public fixture outputs and untouched padding against an independent
implementation. They cover chain kernels only within the signature
workflow. They do not time full signing or verify an entire signature.
