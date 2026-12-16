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
