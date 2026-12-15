# SSZ Uint64 in Fe

This ingot implements the SSZ basic type `Uint64`:

- `encode_u64(value)` returns the eight little-endian serialized bytes.
- `decode_u64(bytes)` accepts an array of any length and returns `Option::Some(value)`
  only for exactly eight bytes. Other lengths return `Option::None`.
- `hash_tree_root_u64(value)` returns the 32-byte SSZ chunk: eight little-endian
  bytes followed by 24 zero bytes.
- `chunk_from_bytes(bytes)` pads up to 32 bytes on the right with zeros, for reuse
  by other basic SSZ types.

The functions are `const fn`, so they can also be used during compile-time
evaluation.

## Tests

```bash
fe test examples/ssz
fe fmt --check examples/ssz
```

The tests use the official `ssz-test-vectors-v0.2.0.tar.gz` archive from the
`ethereum/ssz-specs` release `v0.2.0`:

- sha256: `a4431f19f99b6f153517cc53c96a0aba6e0713255e7283f795452b13ca91a776`
- valid vectors:
  `fixtures/ssz/uint64/valid/default-uint64.json`,
  `fixtures/ssz/uint64/valid/uint64-zero.json`,
  `fixtures/ssz/uint64/valid/uint64-one.json`,
  `fixtures/ssz/uint64/valid/uint64-high_bit.json`,
  `fixtures/ssz/uint64/valid/uint64-max.json`
- invalid vectors:
  `fixtures/ssz/uint64/invalid/empty_input-invalid-uint64.json`,
  `fixtures/ssz/uint64/invalid/uint64-invalid-one_byte_short.json`,
  `fixtures/ssz/uint64/invalid/uint64-invalid-one_byte_long.json`

The test file records the expected serialized bytes and roots from those vectors.
