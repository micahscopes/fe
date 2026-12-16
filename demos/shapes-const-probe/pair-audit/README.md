# Weighted butterfly optimizer control

This isolates the arithmetic of compact's weighted_pair with LimbMul32.
The result packs the sum low and the difference high. Exchange addresses,
storage, synchronization and GPU fault reporting are outside this test.
Run from this directory with FE pointing to the compiler and OUT to scratch.

```sh
set -eu
for i in 0 2; do
    dir="$OUT/o$i"
    "$FE" build . --backend native -O "$i" --emit object,ir --out-dir "$dir"
    cc -O2 check.c "$dir/pair_audit.o" -o "$dir/check"
    "$dir/check"
    grep -Eo ' (br|call|umod|mul) ' "$dir/pair_audit.native.sona" | sort | uniq -c
done
```

Both levels passed 4,096 boundary combinations and 100,000 deterministic
samples on synthesis 3 with Sonatina 8b8ffd875. Static module counts fell
from 253 calls and 93 branches to zero calls and four branches. Two test
Montgomery one and two implement conditional reduction. Four unsigned
remainders remain for the unrestricted input words. These counts include
helpers at O0 and reflect inlining at O2. They measure neither dynamic work
nor the difference from a GPU driver. Compare final device code separately.

## Matched GPU arithmetic experiment

Use two fresh scratch directories containing the compact roundguard shader set
(including the Fe-selected expanded 4-tile artifacts and private passes).
In both, copy selected-expanded-4-{0,9}.wgsl to placed-4-{0,9}.wgsl
respectively. In the second only run

```sh
python translate.py "$OUT/o2/pair_audit.native.sona" "$SECOND"
```

The translator pins the exact native IR, maps scalar operations to WGSL,
structures two known diamonds by hand, and returns the two u32 results
before ABI packing. It retains the GIR exchange address and fault checks.
It is a diagnostic adapter for this one total arithmetic function.
Run compact/resident.rs built with spv_probe on each directory with
arguments DIR native poll placed-auto limbs. This keeps the portable limb
product in both paths. The native extended product replacement depends on
a named helper that the optimized arithmetic inlines away.

RTX 5090, native wgpu Vulkan, 2^22 forward BabyBear, three launches of
the harness per variant in AB BA AB order. Median device microseconds over
rounds 1 through 10 for each process, followed by pooled median:

| cooperative arithmetic | first | second | third | pooled |
|---|---:|---:|---:|---:|
| GIR | 231.152 | 230.848 | 230.000 | 230.848 |
| translated | 217.232 | 217.616 | 218.112 | 217.888 |

All six runs checked every coefficient on dense geometric, perturbed and
constant inputs, plus status and guards. Timing uses the constant inputs.
Host-inclusive run medians varied between 7.0 and 12.9 ms. No stable
host improvement established. The device result includes changes to
inlining, branching and fault plumbing together. It does not isolate
individual Sonatina passes or show a gain over the extended product path.

## Separating the effect of arithmetic fault checks

Copy the first scratch directory above (gir) to siblings redc, sum and
field, then run `python ablate.py PARENT`. This diagnostic edits only
two pinned WGSL files per variant. It preserves the GIR call structure,
fault propagation at call sites, address checks and synchronization.
Run the same harness on each directory. Device medians in microseconds
for successive processes, using limbs throughout:

| checks removed in both cooperative passes | time |
|---|---:|
| all five | 219.760 |
| two reduction additions | 223.136 |
| three field add/sub checks | 227.072 |
| all five | 220.144 |
| none | 230.896 |

The exact products matter. For these calls the inputs are reduced modulo
P or already canonical, and the provider computes the exact high half.
Guard.reducedProduct in ../compact/Guard.lean proves that both additions
fit and reduction restores the invariant for any correction word and
carry at most one. Guard.addSub covers the three remaining checks.
Run `lean ../compact/Guard.lean` to verify these bounds. This does not
verify the shader translation, the high-half provider or the call sites.
A compiler pass needs evidence for those premises. In particular a
user-defined implementation of MulWide32 can return arbitrary words.
Blindly dropping checks for all implementations would change semantics.

Changing the final runner argument from limbs to cooperative uses the
experimental SPIR-V extended multiply in the two cooperative passes.
In ABBA order the original measured 220.736 and 220.944 µs, and field
measured 209.648 and 210.224 µs. Host-inclusive medians ranged from
12.38 to 12.76 ms. All nine ablation and control processes passed the
full dense, perturbed and constant checks. These results motivate
range analysis that composes with target-specific product selection.

## Compiler implementation

The exchange emitter now runs unsigned interval analysis from the checked
entry. It evaluates the actual helper graph for each call context, tracking
flat struct fields and joining both branch environments. The optimization
only removes a pure comparison guarding a single fault when every context
agrees. Argument ranges come from actual operations, including remainder,
masking and partial products. A trait name supplies no range evidence.
Unanalyzed control transfers, references and budget exhaustion keep the
original module. The optimization is local to the exchange entry and
leaves the original interpreter module and all other entry paths alone.

Use the shapes_matrix compact_ntt test with FE_GPU_OUT_DIR to generate
the shader set. Run the resident spv_probe harness with DIR native poll
placed-auto fe-rounds. In a matched comparison replacing only the two
compiler-generated selected-expanded-4 shaders, the RTX 5090 measured
209.712 and 209.824 µs against 221.088 and 220.656 µs before analysis.
Host-inclusive medians were 12.366 and 12.422 ms versus 12.352 and
12.166 ms. All four processes checked every output and guard. Product
mask 5 and the expanded rounds were selected by Fe. No shader edits
from either diagnostic script were used for these measurements.
