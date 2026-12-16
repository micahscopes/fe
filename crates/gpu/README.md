# Fe GPU compatibility backend (deprecated)

New shader code generation belongs in Sonatina's shader target. Keep this
crate available for existing clients, safety fixes and differential tests.
The Fe GPU effect and resource contracts still apply. This deprecation
covers the dedicated lowering to GIR and its WGSL emitter.

## Migration checks

* Compare the same Fe definition, input words, launch geometry and ordered
  faults. Bounds, overflow and assertion failures must preserve the output
  sentinel. A failure must end dependent work. Check inactive lanes too.
* Preserve caller-owned storage, projection identity, enum validity and the
  refusal of unsupported destructors. Never erase a resource or effect to
  fit the target. Run the fixtures under tests as the coverage inventory.
* Carry the checked exchange and ownership rules through layout changes.
  Only remove barriers after checking all readers and writers.
* Preserve the generated host binding contract or migrate both ends with a
  replay. Compare GPU timestamps and full frame latency separately.

The [NTT experiments](../../demos/shapes-const-probe/compact/sonatina/README.md)
cover selected cooperative passes. Orbit still uses the compatibility path.
Its first Sonatina controls are in [the Orbit probe](../../demos/orbit/perturb/sonatina).
Retire each old path when its replacement passes its own tests.
