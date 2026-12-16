# A two-price CTFE loop

The compact transform chooses among complete schedules at compile
time. These standalone files isolate the loop needed to scan prices.
They have identical inputs and expected result. Run from this directory.

```sh
fe check range.fe
fe test --backend native -O 0 range.fe
fe test --backend native -O 0 counter.fe
```

On fe-d972c3be01 the range version reports 3-0073 on the potential
destructor of Range<Known<0>, Known<2>>. It also reports 8-0062 on
start, has, next and at. The explicit counter passes and is used in
the scheduling client. This is a feature request for constant iteration
over a known finite range. Both tests should eventually return four
without permitting arbitrary non-constant iterator methods or cleanup.
The full acceptance test is compact/src/lib.fe, functions short_cover
and placement, with the equivalent range loops followed by the
compact_ntt generation and repricing test.
