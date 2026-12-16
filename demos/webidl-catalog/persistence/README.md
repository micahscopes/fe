# Can the WebGPU catalog survive a compiler process restart?

This isolated workspace enables persistence in Salsa 0.28.5. The Fe compiler
keeps its existing feature set. Each child process builds or restores a small
Salsa database. A query runs the native Fe catalog once for one dictionary
surface and returns its TSV. The driver counts actual catalog executions via
stderr and checks restored results against independent cold runs.

Run the parent README's inventory first. From the output directory containing
`catalog`, `idl/webgpu.idl` and `corpus.tsv`, with `src` still pointing at
the parent source directory, run

```sh
probe="$src/persistence"
cargo build --locked --manifest-path "$probe/Cargo.toml" --target-dir "$PWD/target" --profile test-release
node "$probe/check.mjs" "$PWD/target/test-release/webidl-persistence" corpus.tsv
```

Optionally append the path to a second, byte-distinct build of the catalog
with the same CLI. The driver copies the executables into a fresh temporary
directory under the output directory. Use trusted local builds and snapshots
from the same probe binary only.

| Change between processes | Catalog executions on restore |
| --- | --- |
| None | Neither |
| Rename inherited label in GPUObjectDescriptorBase | GPUBufferDescriptor only |
| Rename entryPoint in GPUProgrammableStage | GPUProgrammableStage only |
| Replace the catalog executable | Both |

The test supplies two separate source slices, one including its base.
That choice sets the invalidation granularity. It assumes the two slices are
already known. It does not measure the work of discovering dependencies in
the full corpus. The tool bytes are a shared tracked input. This makes the
JSON snapshot large (about 429 kB here). Timings include process startup,
reading inputs and rewriting the snapshot on every run.

The persisted values here are plain strings. Reusing Fe CTFE results that
refer to interned compiler objects would also require restoring their
dependencies or converting the results to stable values. A production cache
should reject incompatible compiler and schema versions before loading and
fall back to a cold run on missing or invalid data.
