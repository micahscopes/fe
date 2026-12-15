# Batch inversion from ordered scan

For every field element, return its multiplicative inverse, with zero
mapped to zero. Replace zeros by one during the product scan. The
exclusive prefix before slot i is P[i]. Start the reverse sweep with
the inverse of the total. At step i the carry is the inverse of
P[i] times the safe input at i, taken as one product. Multiplying the
carry by P[i] yields the safe input's inverse. Restore zeros in the
output. Multiplying the carry by the safe input yields the inverse of
P[i] for the next step.

Inversion.lean proves this sweep over arbitrary lists under explicit
field laws. The proof assumes a correct exclusive prefix traversal.
The Fe test compares the shaped scan on both associations and the bush,
the blocked scan and pointwise inversion. It uses F17 and BabyBear with
every position zeroed in turn, alternating zeros, all zeros and no zeros.
The GPU test independently checks canonical residues, zero preservation
and multiplication back to one. It includes noncanonical representatives.

The blocked implementation shares its scan with affine composition.
The child menu for widening products and the resource planner are the
same ones used by the NTT. The three cuts have widths 2, 4 and 16.
The synthetic work model counts 31 squarings and 30 multiplies for
the BabyBear inverse, 32 reverse products and 32 plus the number of
blocks for the scan. It charges eight overhead units per block and
models only the scan's live product slots. The test inverse_menu
checks all six combinations over budgets 0 through 97. These estimates
do not predict device occupancy or account for transfers.

## Measurements

The direct Fe GPU control computes one inverse per invocation.
The two batch kernels compute one row of 16 per invocation. Direct
and roomy use the same limb arithmetic. Tight uses the serial provider.
The table reports medians across two Chromium WebGPU runs on AMD RDNA 3.
Each run rotated the three kernels over 12 timed rounds after a warmup.
The second reversed input sizes and initial kernel order. All outputs,
guards and status words were checked each time.

| Elements | Direct GPU µs | Roomy GPU µs | Tight GPU µs | Direct host ms | Roomy host ms |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 16 | 22.48 | 80.11 | 288.18 | 2.80 | 2.70 |
| 1,024 | 23.30 | 85.04 | 311.85 | 2.70 | 2.80 |
| 16,384 | 74.72 | 86.10 | 312.51 | 2.85 | 2.80 |
| 65,536 | 251.61 | 108.30 | 380.05 | 3.20 | 3.10 |

Host time starts before upload and ends at mapped readback. It includes
output initialization and timestamps. The 2.32-fold device gain at the
largest size gave no consistent end-to-end gain. The first run's pipeline
creation took 44.8 ms direct, 279.9 ms roomy and 401.8 ms tight. Repeat
creation took 6.4, 13.9 and 11.9 ms respectively. Do not assume cold caches.

For a separate CPU control, Node 22.23.5 running Fe Wasm at optimization
level zero took 37.83 ms direct and 9.59 ms roomy per 16,384 elements
on the build machine. These medians include allocation, transfer and
one log callback per output, over ten runs after two warmups. Browser
and CPU tests ran on different machines.

## Reproduce

Run the native tests on this ingot and run lean Inversion.lean.
Build the Wasm ingot and run node inverse-cpu.mjs with its Wasm path.
Export WGSL with FE_GPU_OUT_DIR set when running the fe-gpu shapes_matrix
test nested_inverse. On a secure WebGPU page supporting timestamp queries,
load measure.js and call measure with an object mapping inverse_tight,
inverse_roomy and inverse_direct to their WGSL text, counts [1,64,1024,4096]
and 12 repeats. Counts are rows. Reverse the key order and counts for
the second run. Drop round zero before calculating medians.
