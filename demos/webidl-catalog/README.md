# Webref inventory in Fe

The native command reads the selected files together, indexes definition
headers and member byte ranges and finds primary declarations for partials,
inheritance and includes. The independent checker compares the ledger with
WebIDL2, allowing leading trivia before a syntax node. It checks the source
slice, order, kind, partial flag, name, target, member count and origin.

This restores the inventory checkpoint from the 2026-11-21 session
01a1fe37-9db1-7f73-80a0-d4d329032994, lines 10395 and 42491–42675.
The identifier helper is inlined and mutable locals use current Fe syntax.
The inventory preserves member spans and extracts dictionary field names
and required flags, ordinary operation arities and readonly getters. It does not validate arbitrary
Web IDL, resolve every type or generate an adapter. A matching corpus
ledger alone cannot establish callable coverage. In particular the simple
primary lookup uses a linear scan and rejects duplicate primary names.

From this directory with FE an absolute compiler path and OUT an empty
scratch directory, run the following in Bash with Node and GNU tar.

```sh
set -eu
src=$PWD
"$FE" build --standalone catalog.fe --backend native -O 2 --out-dir "$OUT"
cd "$OUT"
pin=120e44bcf5c8182b7ea0e0fc1df6aec5d00d5724
curl -fsSL "https://codeload.github.com/w3c/webref/tar.gz/$pin" -o pin.tar.gz
curl -fsSL https://registry.npmjs.org/webidl2/-/webidl2-24.5.0.tgz -o parser.tgz
sha256sum -c <<'HASHES'
1f4da00b2bdcedcac0e4a0307e09689940ab15ea108c814be5601db5695b9145  pin.tar.gz
4d55f20a3bdd9724b5040ac2eff10c1120ccb96a3eabda8cfe58e3abe08d9648  parser.tgz
HASHES
tar -xzf pin.tar.gz --strip-components=2 --wildcards '*/ed/idl/*.idl'
tar -xzf parser.tgz package/dist/webidl2.js
export LC_ALL=C
./catalog idl/*.idl > corpus.tsv
node "$src/verify.mjs" idl corpus.tsv "$PWD/package/dist/webidl2.js"
echo 'e1ffbcbd0bd741f3d9b596a0944e0225469eee66e293c0e066fdb4a5da16a9ee  corpus.tsv' | sha256sum -c
node "$src/check-fields.mjs"
node "$src/check-calls.mjs"
```

Replay on synthesis 3 matched 352 files, 3,736 declaration fragments,
11,777 members and 2,108 header links, including 405 cross-file partials.
The ledger had zero unresolved header references. WebIDL2 agreed on all
3,415 dictionary fields and all 571 required markers. Dictionary member
rows append the normalized field name and required flag to the span.

The linked ledger counts both receiver and mixin edges of each includes
declaration. This adds 272 edges over the initial inventory. The command
rejects duplicate primaries, unknown targets, kind conflicts and inheritance
cycles before emitting a surface.

The same comparison matched 2,407 named ordinary operations (46 variadic)
and 2,692 readonly attributes. Interface surface rows append category
(0 excluded, 1 operation, 2 getter), normalized name, minimum argument
count, declared argument count and variadic flag. Special members such as
constructors, indexed getters and async iterables need separate handling.
This projection does not establish argument types or exposure.

From the same output directory run
```sh
./catalog --surface GPUComputePassEncoder idl/*.idl
./catalog --surface HTMLElement idl/*.idl
./catalog --getters Response idl/*.idl
```
Surface rows preserve spans and identify direct members (1), mixins (2),
inherited members (3) and inherited mixins (4). On this pin both setBindGroup
overloads come from GPUBindingCommandsMixin. HTMLElement receives focus
from HTMLOrSVGOrMathMLElement and inherits addEventListener from EventTarget.
The getter projection selects readonly Boolean and unsigned short members
including Body.bodyUsed. This selection still requires exposure, conversion
and ownership checks before binding to browser calls.

### NTT preview host experiment

From the catalog output directory with the pinned IDL and WebIDL2 above,
set SRC to the absolute demos/webidl-catalog directory and COMPACT to the
absolute demos/shapes-const-probe/compact directory.

```sh
export LC_ALL=C
types=Navigator,GPU,GPUAdapter,GPUDevice,GPUDeviceLostInfo,GPUQueue,GPUBuffer,GPUComputePipeline,GPUCommandEncoder,GPUComputePassEncoder,GPUBufferDescriptor,GPUBindGroupDescriptor,GPUBindGroupEntry,GPUBufferBinding,GPUShaderModuleDescriptor,GPUComputePipelineDescriptor,GPUProgrammableStage
./catalog --surface "$types" idl/*.idl >batch.tsv
node "$SRC/preview-host.mjs" "$COMPACT/launch.js" gpu-host.js batch.tsv
cmp gpu-host.js "$COMPACT/gpu-host.js"
```

Fe resolves member spans and projects callable metadata. The generator reads
explicit host calls in launch.js and its readback adapter, writes the 25 methods, five getters and seven dictionary constructors
and records their overloads in gpu-host.js.json. The standard preview
bundles the checked-in gpu-host.js directly. No client rewriting occurs.
Removing the binding mixin from the compute pass surface must fail
generation at setBindGroup.
Browser overload conversion and exception handling still apply. Dictionary projections list fields in argument order. Inherited required
fields must be present. Optional fields absent from the projection keep
browser defaults. WebIDL2 is only a comparison oracle. The JavaScript
client chooses arguments. The shared generated adapter routes asynchronous replies.

Check a missing inherited field from the catalog output directory.

```sh
sed 's/GPUComputePipelineDescriptor_make_layout_compute/GPUComputePipelineDescriptor_make_compute/' \
    "$COMPACT/launch.js" >missing.js
if node "$SRC/preview-host.mjs" missing.js rejected.js batch.tsv 2>missing.log
then
    exit 1
fi
grep 'missing GPUComputePipelineDescriptor.layout' missing.log
```

Load compact/check-preview.js in a secure WebGPU browser context and pass
the hosted HTML string to checkPreview and checkCatalogHost separately.
The latter counts calls in a disposable frame for the current five profiles.

checkCatalogLoss uses a disposable device to exercise the loss message
getter and checks rejection of wrong receivers for all five getters.
The promise-valued lost getter can report the error asynchronously.

The batch command reads and links the corpus once. On the shared lab
machine the median wall time over five warm runs for all 17 surfaces
and JS generation went from 8.965 s to 1.339 s. Both the wrappers and
the provenance manifest matched byte for byte. This measures the preview
subset. The separately built native catalog executable took 24.628 s
to compile once with the existing Fe compiler at O2. The complete
inventory with TSV serialization took a median 5.803 s. Normal preview
packaging reads the checked-in bindings and skips these steps.

## Borrowed words for WebGPU uploads

The Fe ingot `wasm_words` provides the WordSink effect. Its Wasm provider
borrows a MemVec of u32 for one synchronous host call. The import receives
a key, linear memory address and word count. It returns success after
copying the initialized words. The Fe producer reports the accepted
count. The import is the ingot's only unsafe call. Each client explicitly
trusts this dependency.

The application packagers call wordBinding with the Wasm bytes, matching
Fe manifest and producer name. The generator checks the module digest,
import shape, unsigned producer signature and exported name. It emits a
producer-specific wrapper around a shared JavaScript receiver. Each call
has an expected key, minimum, maximum and stride in words. A receiver
must deliver exactly once before return. A nested call, missing reply,
wrong key, bad range or disagreement on the count fails the operation.
After return the copy can be passed to the catalog's generated WebIDL
writeBuffer method. No browser operation receives the original Fe view.

Build both ingots to DIR and run the adapter tests from the repository root.

```sh
node demos/webidl-catalog/check-word-binding.mjs DIR/perturb_reference.wasm DIR/shapes_const_compact.wasm
```

The tests include simulated memory growth, stale metadata and invalid
nested calls. The explorer's check-launch and Orbit's check-packet
independently check actual contents. This adapter supports synchronous,
nonempty u32 buffers. Callers still provide the semantic extent and key.


### Asynchronous GPU readback

Pass a completion descriptor as the fourth argument to `wordBinding`.
The two `reply.mjs` files describe the Fe resolver name and its ordered
fields after state and ticket. The packager checks names, Fe types and
Wasm widths against the manifest. Exchanging the two u64 epochs or the
two u32 result fields must fail even though their Wasm widths agree.
This check assumes the manifest was generated with the module.

The generated port retains one ticket per reader across submission and
mapping. It lends the range synchronously, then unmaps once even on a
trap. Rejection supplies no range and never unmaps. Orbit resolves the
original epoch against the current epoch before copying pixels. The NTT
explorer checks the result before resolving a successful mapping and
aborts the profile on rejection. Run the word binding checks above and
`node demos/orbit/perturb/check-lifetime.mjs DIR` to exercise the two
protocols. The preview generator now refuses an unsupported explicit
host call. Test this in the same catalog output directory as above.

```sh
cp "$COMPACT/launch.js" unsupported.js
echo 'host.Window_requestAnimationFrame(window, callback)' >>unsupported.js
if node "$SRC/preview-host.mjs" unsupported.js rejected.js batch.tsv 2>unsupported.log
then
    exit 1
fi
grep 'unsupported preview binding Window_requestAnimationFrame' unsupported.log
```

### One-shot Window animation callbacks

The GPU preview table still rejects Window operations. Orbit uses a
separate projection for this callback pair. From the pinned Webref
directory, with SRC as above and OUT an absolute output directory, run

```sh
LC_ALL=C ./catalog --surface Window idl/*.idl >"$OUT/window.tsv"
node "$SRC/frame-provider.mjs" "$OUT/window.tsv" "$OUT"
cmp "$OUT/frame-host.js" "$SRC/frame-host.js"
cmp "$OUT/frame_idl.fe" "$SRC/../orbit/fe/orbit_camera/src/frame_idl.fe"
sed '/AnimationFrameProvider.*cancelAnimationFrame/d' "$OUT/window.tsv" >"$OUT/missing.tsv"
if node "$SRC/frame-provider.mjs" "$OUT/missing.tsv" "$OUT" 2>"$OUT/missing.log"
then
    exit 1
fi
grep cancelAnimationFrame "$OUT/missing.log"
```

The Fe linker supplies Window's two mixin members and byte ranges.
The projector checks their exact signatures and the callback declaration
in the pinned HTML IDL. It writes the flattened interface and receiver
calls. The camera parses that interface at compile time and generates
the request and cancellation commands. The packager checks the Wasm
digest and the order, labels and widths of the two camera exports before
embedding the adapter. This projection handles one timestamp callback
per request. It does not cover general callback conversion or EventTarget.

### Persistent input subscriptions

Orbit and the NTT explorer both use `ingots/web_events`. Its Fe
metaprogram parses reduced WebIDL and emits listener registrations as
target, event kind and handler triples. The shared `subscribeEvents`
adapter checks every slot and rejects duplicate target and kind pairs
before registering. It holds the exact callback objects for removal,
unwinds a failed registration prefix and ignores late deliveries.
Both clients use capture=false. Orbit explicitly sets passive=false
for wheel events. Pointer capture is a separate Element operation.

To regenerate Orbit's receiver calls and field projections, run the
following from the pinned Webref directory with SRC and OUT as above.

```sh
types=EventTarget,Element,Event,PointerEvent,WheelEvent,MouseEvent,DOMRect,AddEventListenerOptions
LC_ALL=C ./catalog --surface "$types" idl/*.idl >"$OUT/input.tsv"
node "$SRC/input-provider.mjs" "$OUT/input.tsv" "$OUT/input-host.js"
cmp "$OUT/input-host.js" "$SRC/input-host.js"
sed '/WheelEvent.*MouseEvent.*clientX/d' "$OUT/input.tsv" >"$OUT/missing-input.tsv"
if node "$SRC/input-provider.mjs" "$OUT/missing-input.tsv" "$OUT/bad.js" 2>"$OUT/missing-input.log"
then
    exit 1
fi
grep WheelEvent.clientX "$OUT/missing-input.log"
```

The generator checks the pinned declarations, including inherited
members, against the types consumed by this adapter. The event names
and the typed projection are still selected explicitly. It supports the
two input families here, with the browser supplying native event objects.

### Orbit retry worker

From the pinned catalog directory, with SRC set to the absolute path of demos/webidl-catalog, run

```sh
LC_ALL=C ./catalog --surface Worker,DedicatedWorkerGlobalScope,URL,Blob idl/*.idl >worker-orbit.tsv
node "$SRC/worker-provider.mjs" worker-orbit.tsv worker-host.js
cmp worker-host.js "$SRC/worker-host.js"
```

The generator checks both one-argument postMessage overloads and terminate. For constructors and static URL methods the current catalog supplies spans only. The generator verifies those complete declarations before emitting the adapter. Browser event hooks and the retry message format are explicit. The Orbit exporter checks the Fe retry signature against the Wasm manifest in perturb/retry.mjs.
