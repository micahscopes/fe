# Orbit shader fixtures

`orbit_reference_gir` checks both `demos/orbit/site/generated/main.wgsl` and the
compiler's WGSL output against `phone-verified.wgsl`, byte for byte.

| Fixture | Origin | Bytes | SHA-256 |
| --- | --- | ---: | --- |
| `phone-verified.wgsl` | Shader embedded in `workers/phone-final/bundle/orbit-webgpu.html` in the `web-gpu-20261214` archive | 13,540 | `19a6e0d40a8a4318e496d822417fb385208bb32fffa94fa7ef7c638609925457` |
| `phone-verified-historical.wgsl` | Previous served shader, verified on two phones | 12,445 | `2af125da3d274b26fefb91e2f03acc555cafa41a34bfdd0edea7d7e6a37de44a` |
| `closure-candidate.wgsl` | `orbit_stage` output at `e7bde4146c104476548aedc60d7facd99d59827f`, recorded in `workers/shader-origin/run1.out-dir` in the `web-gpu-20261214` archive | 14,542 | `3e034ad06f2dcd2e5739ba7ca3bf04093f01554ce0c63ab614b1e8e4ee5f39c1` |
| `integrated-candidate.wgsl` | `orbit_stage` output at `245ce6e30b33d0030e0170ac1c5f264acdde7201`, recorded in `workers/guard-integrated/run1.out-dir` in the `web-gpu-20261214` archive | 13,540 | `19a6e0d40a8a4318e496d822417fb385208bb32fffa94fa7ef7c638609925457` |

The served shader is byte-identical to `integrated-candidate.wgsl`. The
integrated guard run validated those bytes with Naga and ran them on the
llvmpipe Vulkan adapter. The archived bundle's phone results are recorded in
`workers/phone-final/REPORT.md`.
