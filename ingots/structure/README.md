# structure

Containers, scan and the number-theoretic transform in Fe, after Elliott,
"Generic Functional Parallel Algorithms: Scan and FFT" (ICFP 2017). The
transform runs on the CPU over a small prime field and is checked against
direct O(n^2) evaluation. The negative-wrap product used by lattice schemes
is built on it.

## Meaning

Every container is a representable functor: a value of `S<A>` is a function
from a finite index set `Ix(S)` to `A`, with one shape and no empty case.

| Container | Index set | Size |
|---|---|---|
| `Par1` | `{0}` | 1 |
| `Pair` | `{0, 1}` | 2 |
| `Comp<G, F>` | `Ix(G) x Ix(F)` | `\|G\| * \|F\|` |
| `RPow<H, N>` | `Ix(H)^N`, outermost factor first | `\|H\|^N` |
| `LPow<H, N>` | `Ix(H)^N`, innermost factor first | `\|H\|^N` |
| `Bush<N>` | `Ix(Bush<N-1>)^2`, `Ix(Bush<0>) = {0, 1}` | `2^(2^N)` |

`RPow`, `LPow` and `Bush` are recursive type functions; instances are written
only for `Par1`, `Pair` and `Comp`. Positions have a flat order (row-major,
outer container first), which `from_array`, `to_array` and `Index::at` use.
The transform of a container of shape `S` has shape `Out(S)`, with
`Out(Comp<G, F>) = Comp<Out(F), Out(G)>`; the output is in natural order with
no bit reversal. The module comments state the laws each instance satisfies.

## Layout

| Module | Contents |
|---|---|
| `field` | `Field`, `NttField`, `Fp<P, G>`, `pow`, `F17`, `BabyBear` |
| `monoid` | `Monoid<A>`, `Sum`, `Product`, `Count` |
| `blocks` | `Par1`, `Pair`, `Comp`, `Ap` |
| `shapes` | `RPow`, `LPow`, `Bush` |
| `container` | `Shape`, `MapUnder`, `Zip`, `Repeat`, `Transpose`, `LScan`, `Container`, `Index` and their instances |
| `fft` | `Fft`, `powers`, `inverse`, `negacyclic_mul` |
| `flat` | `iota`, `from_array`, `to_array`, `dft`, `negacyclic_direct`, `check_shape`: conversions and oracles |

`Fp<P, G>` requires `P < 2^32`. Core `Applicative` is unchanged; `Zip` and
`Repeat` stand where it would (its `pure` cannot be implemented for a
container with two positions).

## Tests

Each test file is a small ingot under `tests/` that depends on this one, so a
run compiles only the shapes it names. Run one at a time:

    fe test ingots/structure/tests/laws
    fe test ingots/structure/tests/rpow      # also lpow, bush, babybear, round_trip, nega, field

Compile time grows quickly with the number of shapes a file instantiates (a
debug build of `fe` takes minutes for a file with several transform shapes).

## Workarounds

- `MapUnder`. The natural `Functor` instance for `Comp<G, F>` maps `F::map`
  inside a closure that captures the function, which the capture rule refuses
  until closures may capture a view of a non-copyable value. `map_under` is
  that closure written as a method. It is deleted when that rule exists.
- `Ap<X, K>` stands for `X<K>` where `X` is a computed or associated container
  (`<S as Fft>::Out<K>` is refused today).
- `inverse` and `negacyclic_mul` state `<<S as Fft>::Out as Fft>::Out:
  Container`, which `Fft` already declares, because a bound declared on an
  associated type is not found two projections deep.
- Shapes are named through a qualified path, `<RPow<Pair, 3> as Fft>::fft`,
  because `RPow<Pair, 3>::fft` is refused today.
- Size agreement (`S::SIZE == N`) is a run-time `assert` in `from_array`; a
  condition that forwards an associated constant is not accepted yet.
