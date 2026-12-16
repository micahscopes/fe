# One Orbit computation, several targets

The portable definition lives in perturb_reference. A single-word
input is sufficient to specialize one camera to a checked map. The
home constants are the camera's Q96 expansion, zoom bits and budget.
Changing the user camera at runtime will require a shared input record.
The full home entry is a migration test. A successful norm alone does
not qualify a backend to replace the renderer.

| Boundary | Shared invariant | Decision left to the consumer |
| --- | --- | --- |
| Fe definition | One escape decision, one ordered chain of faults. The distance estimate affects only colour. | Direct evaluation or a certified prefix followed by the same recurrence. |
| Fe schedule | Rank feasible choices with parallel_plan. Expose the cost of the chosen implementation to its parent. | Compile-time limb prices and setup cost. Actual certified prefix lengths depend on the view. |
| Portable IR | Value types, effects, calls, control flow and checked failures survive specialization. | Today the input is the Wasm-flavoured Sonatina dump. Replace recognition of Wasm panic calls with a typed failure before ABI lowering. |
| Compute program | The same inputs, outputs, fault channel, launch shape and ownership obligations apply to each target. | Checked maps allow lane-local exits. Cooperative exchanges require total helpers and uniform barriers. |
| Target writer | Reflect the bindings each entry actually uses. | WGSL sanitizes names. SPIR-V binds descriptor sets. Only a proven exchange may omit initialization of shared memory. |
| Host | A failed lane preserves the sentinel. A partial final group touches neither output nor status beyond the input. | The generated WebGPU bridge and a native Vulkan host implement different submission and readback operations. |

Keep the browser and device APIs out of the mathematical definition.
A CUDA lowering needs its own checked status and ownership tests. Wasm
and EVM can evaluate the same arithmetic without emulating GPU barriers.

## Reproduce from the Fe root

Use a synthesis compiler and the Sonatina shader-backend example
emit_checked_map. OUT is an absolute build directory.

```sh
probe=demos/orbit/perturb/sonatina
fe build "$probe" --backend wasm -O 2 --emit ir,wasm --out-dir "$OUT"
for entry in orbit_norm orbit_order orbit_product; do
    "$EMIT" "$OUT/sona_orbit.wasm.sona" "$OUT/$entry.wgsl" "$entry"
    "$EMIT" "$OUT/sona_orbit.wasm.sona" "$OUT/$entry.spv" "$entry"
    node "$probe/check.mjs" "$OUT" "$entry" > "$OUT/$entry.js"
done
"$EMIT" "$OUT/sona_orbit.wasm.sona" "$OUT/orbit_home.wgsl" orbit_home
```

Invoke each generated async function in a WebGPU context. Each case
first tests Wasm values and exact 36-byte revert payloads. The device
check uses the NTT record harness and checks the corresponding output
and status words independently, including guard words. SPIR-V generation
by itself gives no evidence of Vulkan execution.

For the whole camera replay, CONTROL contains the Fe camera and reference
Wasm exports, their manifests, and the compatibility explorer_preview.wgsl.

```sh
node "$probe/check-home.mjs" "$OUT" "$CONTROL" > "$OUT/home.js"
```

The generator checks 32 interval witnesses with 1,024 fractional bits.
The resulting async function checks all 16,384 packed Wasm outputs against
the compatibility renderer. It is a prerequisite for interpreting a
difference in the new GPU backend. It does not execute a Sonatina shader.

### Native replay

Each control writes a little-endian cases file with one input, expected
fault and expected output per row. The NTT and checked-map replays use
the same SPIRV-Tools validator. Build
`demos/shapes-const-probe/compact/sonatina/checked-vulkan.rs` with Rust
2024, wgpu 29, pollster 0.4 and the SPIRV-Tools C library. Run only on
the trusted compiler artifacts produced above. The replay binds the input
at its exact size and extends both output bindings by one sentinel word.

```sh
checked-vulkan "$OUT" orbit_norm orbit_order orbit_product
```

On the RTX 5090 and Slab RDNA3 the three controls each matched all
4,097 rows, including 1,761 norm assertions, three ordered arithmetic
failures and 2,046 product overflows. The product oracle uses BigInt.
These results establish agreement on the tested cases. No speed
comparison between devices follows from them.
