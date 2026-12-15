# Whole-submission admission model

Run `fe test demos/gpu_submission`. The example inputs are model costs,
not device timings. The generated receiver would obtain the gate proof,
worst-case costs, resource bounds and current free space from trusted
provider state. The request cannot choose them.

For a whole-submission watchdog, two passes costing 600,000 and 500,000
steps fit separately under a million-step limit. Together they exceed it.
Reject the composite before reservation. The caller can post separate
passes and await each successful result. Under a per-stage clock the
same bound permits the composite. The four-stage example models a
16-point transform and tests exact fit, missing proof and pressure.

The footprint tests specify the rows needed by the two input roles of
Fade and by the vertical blur. A host must additionally check identity,
generation, grade, row coverage and completion of each lease. This model
does not implement the pool or a device submission.
