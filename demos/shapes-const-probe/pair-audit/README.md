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
