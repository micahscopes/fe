# Exercising the GPU arithmetic through the Fe specification

The transform and this proof client share the `wide32` ingot. The two contract arms expose its providers because this version of the exporter starts at a contract. The only extra arithmetic in the fixture joins high and low words for the response.

Use a clean Fe exporter at `5064417bb9840f33675c947fe26fd75c5371cdc5`, the matching fe-spec reader at `ae5832a17d391c16cc75411f8fa26ac8a48a36eb` and Lean 4.35.0. From this directory run

```sh
./check.sh /path/to/fe /path/to/fe-spec /path/to/existing/scratch
```

The command creates fresh IR files. Sources.lean checks the compiler revision and compares the recorded Keccak digests for the Fe client and the shared arithmetic file with their current bytes. Check.lean links the exports, checks program well-formedness and runs both arms with type checks after each interpreter step. For each ordered pair of fifteen inputs, it compares the entire ABI return word to a natural-number product. Inputs include transitions across 16-bit limbs, the field modulus and maximal 32-bit words.

Two separate failures are required. Substituting modified source beneath the original IR must fail the digest check. Exporting that modified source again must pass the source check and fail the arithmetic comparison.

The independent proofs in `../Nested.lean` establish arithmetic identities and bounds for all limbs in their mathematical model. The checks here exercise the emitted program on finite inputs. An all-input proof about those normalized bodies and a correspondence proof for GPU lowering remain open. The source digests identify inputs to a trusted local build. They do not certify compiler behavior.
