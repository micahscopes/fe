//! Compute stages written as entries of the gpu target: `pub fn main() uses (...)` with the
//! abilities of `std::gpu`. Each stage fixture is lowered, printed as a complete WGSL compute
//! shader, validated with Naga, and run on a wgpu adapter. The output buffer is compared with
//! an oracle written directly in Rust and with the GIR interpreter running the stage once per
//! invocation. Also the refusals: conflicting element types, `bool` elements, providers with
//! run-time data, and the Ethereum targets.
//!
//! The adapter is chosen by the environment variable `FE_GPU_ADAPTER` (case-insensitive
//! substring of the adapter name); the default is the first adapter wgpu enumerates.

mod common;

use ::common::compilation::Target;
use common::rng::Rng;
use common::{device, diagnostics_for, find_func, naga_roundtrip, with_fixture, with_source};
use fe_gpu::gir::{Access, Binding, Manifest, Module, Ty, Val};
use fe_gpu::interp::{Dispatch, StageState, run, run_dispatch};
use fe_gpu::lower::{Options, lower_function, lower_function_with};
use hir::analysis::ty::corelib::{
    RuntimeBuiltinFuncKind, resolve_lib_func_path, runtime_builtin_func_kind,
};
use std::collections::BTreeMap;

const WORKGROUP: usize = 64;
/// Not a multiple of the workgroup size, so the bounds test of each stage matters.
const N: usize = 1037;
/// Enough workgroups that some invocations lie past the end of every buffer.
const WORKGROUPS: usize = N.div_ceil(WORKGROUP) + 1;
const THREADS: usize = WORKGROUPS * WORKGROUP;
const SENTINEL: u32 = 0xDEAD_BEEF;

fn read_fixture(name: &str) -> String {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read_to_string(path).expect("fixture should load")
}

// ----- inputs and oracles -----

/// Pseudo-random words that include 0 and `u32::MAX` at both ends.
fn words(seed: u64, n: usize) -> Vec<u32> {
    let mut rng = Rng(seed);
    let mut v: Vec<u32> = (0..n).map(|_| rng.next_u32()).collect();
    v[0] = 0;
    v[1] = u32::MAX;
    v[2] = u32::MAX - 1;
    v[3] = 1;
    v[n - 2] = 0;
    v[n - 1] = u32::MAX;
    v
}

/// What a stage run is given and expected to leave in its output slot.
struct Case {
    name: &'static str,
    buffers: BTreeMap<u32, Vec<u32>>,
    output: u32,
    want: Vec<u32>,
}

/// An output buffer of `THREADS` words holding `SENTINEL`, so a write by an invocation past the
/// end of the input is visible.
fn sentinel_out() -> Vec<u32> {
    vec![SENTINEL; THREADS]
}

fn case_add_one() -> Case {
    let src = words(0x5eed_0001, N);
    let mut want = sentinel_out();
    for i in 0..N {
        want[i] = src[i].wrapping_add(1);
    }
    Case {
        name: "stage_add_one",
        buffers: BTreeMap::from([(0, src), (1, sentinel_out())]),
        output: 1,
        want,
    }
}

fn case_pair_sum() -> Case {
    let a = words(0x5eed_0002, N);
    let b = words(0x5eed_0003, N);
    let mut want = sentinel_out();
    for i in 0..N {
        want[i] = a[i].wrapping_mul(3).wrapping_add(b[i]);
    }
    Case {
        name: "stage_pair_sum",
        buffers: BTreeMap::from([(0, a), (1, b), (2, sentinel_out())]),
        output: 2,
        want,
    }
}

fn case_prefix_window() -> Case {
    let src = words(0x5eed_0004, N);
    let mut want = sentinel_out();
    for i in 0..N {
        want[i] = src[i..(i + 8).min(N)]
            .iter()
            .fold(0u32, |sum, w| sum.wrapping_add(*w));
    }
    Case {
        name: "stage_prefix_window",
        buffers: BTreeMap::from([(0, src), (1, sentinel_out())]),
        output: 1,
        want,
    }
}

// ----- the interpreter -----

/// Run the stage once per invocation on the CPU, in increasing order of position.
fn interpret(
    module: &Module,
    root: usize,
    buffers: &BTreeMap<u32, Vec<u32>>,
) -> BTreeMap<u32, Vec<u32>> {
    let mut state = StageState {
        buffers: buffers.clone(),
        global_x: 0,
    };
    let outcome = run_dispatch(module, root, &mut state, THREADS as u32)
        .unwrap_or_else(|e| panic!("interpreter: {e}"));
    assert_eq!(
        outcome,
        Dispatch::Completed,
        "no invocation of these cases faults"
    );
    state.buffers
}

// ----- the adapter -----

/// Bind every buffer of `buffers` at its slot, dispatch `WORKGROUPS` workgroups and read back
/// `output`. `status` says whether the shader has a status binding; no invocation of a case of
/// these tests may fault, so the word must stay zero. Returns the output words, the milliseconds
/// spent creating the pipeline and the adapter name.
fn run_on_gpu(
    text: &str,
    buffers: &BTreeMap<u32, Vec<u32>>,
    output: u32,
    status: bool,
) -> (Vec<u32>, f64, String) {
    let run = device::run_stage(text, buffers, output, WORKGROUPS as u32, status);
    if let Some(word) = run.status {
        assert_eq!(word, 0, "an invocation reported a fault");
    }
    (run.output, run.pipeline_ms, run.adapter)
}

fn mismatches(got: &[u32], want: &[u32]) -> usize {
    got.len().abs_diff(want.len()) + got.iter().zip(want).filter(|(a, b)| a != b).count()
}

// ----- the stages -----

fn run_case(case: Case) {
    let fixture = format!("{}.fe", case.name);
    with_fixture(&fixture, |db, top_mod| {
        let main = find_func(db, top_mod, "main").expect("entry `main`");
        let lowered =
            lower_function_with(db, main, Options::default()).unwrap_or_else(|e| panic!("{e}"));
        let manifest = lowered.manifest.clone().expect("a stage has a manifest");
        assert_eq!(
            lowered.module.stage.as_ref().map(|s| &s.manifest),
            Some(&manifest)
        );
        let text = fe_gpu::wgsl::print_module(&lowered.module)
            .unwrap_or_else(|e| panic!("print failed: {e}"));
        naga_roundtrip(&text).unwrap_or_else(|e| panic!("naga rejected:\n{e}"));
        if let Some(out_dir) = common::out_dir() {
            let wgsl_dir = out_dir.join("wgsl");
            std::fs::create_dir_all(&wgsl_dir).expect("create the wgsl directory");
            std::fs::write(wgsl_dir.join(format!("{}.wgsl", case.name)), &text)
                .expect("write wgsl");
        }
        println!("WGSL {}\n{text}", case.name);

        // The slots of the manifest are the slots the case binds.
        let slots: Vec<u32> = manifest.buffers.iter().map(|b| b.slot).collect();
        assert_eq!(slots, case.buffers.keys().copied().collect::<Vec<_>>());

        let (gpu_out, pipeline_ms, adapter) =
            run_on_gpu(&text, &case.buffers, case.output, manifest.status);
        let interp_out = interpret(&lowered.module, lowered.root, &case.buffers);
        let mismatches_oracle = mismatches(&gpu_out, &case.want);
        let mismatches_interp = mismatches(&gpu_out, &interp_out[&case.output]);
        println!("ADAPTER {adapter}");
        println!(
            "STAGERUN {} bytes={} bindings={} status_binding={} elements={} mismatches_oracle={} mismatches_interp={} pipeline_ms={:.2}",
            case.name,
            text.len(),
            manifest.buffers.len(),
            manifest.status as u8,
            N,
            mismatches_oracle,
            mismatches_interp,
            pipeline_ms
        );
        // The interpreter must agree with the oracle too, independently of the adapter.
        assert_eq!(
            mismatches(&interp_out[&case.output], &case.want),
            0,
            "{}: interpreter vs oracle",
            case.name
        );
        assert_eq!(mismatches_oracle, 0, "{}: adapter vs oracle", case.name);
        assert_eq!(
            mismatches_interp, 0,
            "{}: adapter vs interpreter",
            case.name
        );
    });
}

#[test]
fn stage_add_one() {
    run_case(case_add_one());
}

#[test]
fn stage_pair_sum() {
    run_case(case_pair_sum());
}

#[test]
fn stage_prefix_window() {
    run_case(case_prefix_window());
}

// ----- the manifest -----

fn lowering_error(source: &str) -> String {
    with_source("stage_refusal.fe", source, Target::Gpu, |db, top_mod| {
        let f = find_func(db, top_mod, "main").expect("entry `main`");
        match lower_function(db, f) {
            Ok(_) => panic!("lowering was expected to be refused"),
            Err(e) => e.to_string(),
        }
    })
}

#[test]
fn refuses_one_slot_with_two_element_types() {
    let err = lowering_error(
        r#"
use std::gpu::ReadBuffer

pub fn main() uses (a: ReadBuffer<0, u32>, b: ReadBuffer<0, i32>) {
    let x: u32 = a.load(0)
    let y: i32 = b.load(0)
}
"#,
    );
    println!("REFUSED_TWO_ELEMENT_TYPES {err}");
    assert!(err.contains("slot 0"), "{err}");
    assert!(err.contains("one element type"), "{err}");
}

#[test]
fn refuses_read_and_write_of_a_slot_with_different_element_types() {
    let err = lowering_error(
        r#"
use std::gpu::{ReadBuffer, WriteBuffer}

pub fn main() uses (a: ReadBuffer<0, u32>, b: mut WriteBuffer<0, i32>) {
    let x: u32 = a.load(0)
    b.store(0, 1)
}
"#,
    );
    println!("REFUSED_READ_WRITE_TYPES {err}");
    assert!(err.contains("slot 0"), "{err}");
    assert!(err.contains("one element type"), "{err}");
}

#[test]
fn refuses_bool_elements() {
    let err = lowering_error(
        r#"
use std::gpu::ReadBuffer

pub fn main() uses (a: ReadBuffer<0, bool>) {
    let x: bool = a.load(0)
}
"#,
    );
    println!("REFUSED_BOOL {err}");
    assert!(
        err.contains("`bool` buffer elements are not supported"),
        "{err}"
    );
}

/// The same slot required for reading and for writing, with one element type, is one
/// `read_write` binding. The stage updates the buffer in place.
#[test]
fn one_slot_read_and_written_is_one_read_write_binding() {
    let source = r#"
use std::gpu::{Invocation, ReadBuffer, WriteBuffer}

#[arithmetic(unchecked)]
pub fn main() uses (at: Invocation, a: ReadBuffer<0, u32>, b: mut WriteBuffer<0, u32>) {
    let i: usize = at.global_x() as usize
    if i < a.len() {
        b.store(i, a.load(i) + 1)
    }
}
"#;
    with_source("stage_in_place.fe", source, Target::Gpu, |db, top_mod| {
        let main = find_func(db, top_mod, "main").expect("entry `main`");
        let lowered = lower_function(db, main).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            lowered.manifest,
            Some(Manifest {
                buffers: vec![Binding {
                    slot: 0,
                    elem: Ty::U32,
                    access: Access::ReadWrite
                }],
                // `load` and `store` check their index against the length of the buffer.
                status: true,
            })
        );
        let text = fe_gpu::wgsl::print_module(&lowered.module).expect("print");
        naga_roundtrip(&text).unwrap_or_else(|e| panic!("naga rejected:\n{e}"));
        assert_eq!(text.matches("@group(0) @binding(").count(), 1, "{text}");
        assert_eq!(text.matches("@group(1) @binding(0)").count(), 1, "{text}");
        assert!(
            text.contains("@group(0) @binding(0) var<storage, read_write> buf0: array<u32>;"),
            "{text}"
        );
        let input = words(0x5eed_0005, N);
        let buffers = BTreeMap::from([(0, input.clone())]);
        let want: Vec<u32> = input.iter().map(|w| w.wrapping_add(1)).collect();
        let interp = interpret(&lowered.module, lowered.root, &buffers);
        assert_eq!(mismatches(&interp[&0], &want), 0, "interpreter vs oracle");
        let (gpu_out, _, _) = run_on_gpu(&text, &buffers, 0, true);
        assert_eq!(mismatches(&gpu_out, &want), 0, "adapter vs oracle");
        println!("IN_PLACE bindings=1 mismatches=0");
    });
}

/// A provider written in Fe, with data of its own, supplied by `with`: refused for now.
#[test]
fn refuses_a_provider_with_run_time_data() {
    let source = r#"
use std::gpu::ReadBuffer

struct Mock {
    data: [u32; 4],
}

impl ReadBuffer<0, u32> for Mock {
    fn load(self, _ index: usize) -> u32 {
        self.data[index]
    }
    fn len(self) -> usize {
        4
    }
}

fn first() -> u32 uses (src: ReadBuffer<0, u32>) {
    src.load(0)
}

pub fn main() -> u32 {
    var m = Mock { data: [1, 2, 3, 4] }
    with (ReadBuffer<0, u32> = m) {
        first()
    }
}
"#;
    let err = lowering_error(source);
    println!("REFUSED_FE_PROVIDER {err}");
    assert!(err.contains("`Mock`"), "{err}");
    assert!(err.contains("run-time data"), "{err}");
}

// ----- targets and identity -----

#[test]
fn refuses_stage_on_evm() {
    let source = read_fixture("stage_add_one.fe");
    let diags = diagnostics_for("stage_add_one.fe", &source, Target::Evm);
    println!("STAGE_ON_EVM\n{diags}");
    assert!(
        !diags.is_empty(),
        "the evm root must not supply the gpu abilities"
    );
    assert!(
        diags.contains("the root effect `Evm` does not provide `Invocation`"),
        "{diags}"
    );
    assert!(
        diags.contains("the root effect `Evm` does not provide `ReadBuffer<0, u32>`"),
        "{diags}"
    );
}

/// The adapters are the library functions at their paths, and nothing else: a function of a
/// program that has the same name is an ordinary function.
#[test]
fn adapters_are_identified_by_resolved_path() {
    let source = r#"
fn sys_gpu_load(_ slot: usize, _ index: usize) -> u32 {
    7
}

pub fn main() -> u32 {
    sys_gpu_load(0, 1)
}
"#;
    with_source("stage_namesake.fe", source, Target::Gpu, |db, top_mod| {
        let main = find_func(db, top_mod, "main").expect("main");
        let user = find_func(db, top_mod, "sys_gpu_load").expect("user function");
        assert_eq!(runtime_builtin_func_kind(db, user), None);
        for (path, kind) in [
            (
                "std::gpu::sys_gpu_global_x",
                RuntimeBuiltinFuncKind::GpuGlobalX,
            ),
            ("std::gpu::sys_gpu_len", RuntimeBuiltinFuncKind::GpuLen),
            ("std::gpu::sys_gpu_load", RuntimeBuiltinFuncKind::GpuLoad),
            ("std::gpu::sys_gpu_store", RuntimeBuiltinFuncKind::GpuStore),
        ] {
            let lib = resolve_lib_func_path(db, main.scope(), path)
                .unwrap_or_else(|| panic!("{path} resolves"));
            assert_eq!(runtime_builtin_func_kind(db, lib), Some(kind), "{path}");
        }
        let lowered = lower_function(db, main).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(lowered.manifest, None);
        assert!(lowered.module.stage.is_none());
        let text = fe_gpu::wgsl::print_module(&lowered.module).expect("print");
        assert!(!text.contains("var<storage"), "{text}");
        let out = run(&lowered.module, lowered.root, vec![]).expect("run");
        assert_eq!(out.ret, Some(Val::U32(7)));
    });
}

/// Generated signatures and bodies must carry ordinary stage effects all
/// the way to lowering, including fault behavior for a short destination.
#[test]
fn generated_stage_preserves_effects() {
    with_fixture("generated_stage.fe", |db, top| {
        let entry = find_func(db, top, "entry").unwrap();
        let lowered = lower_function(db, entry).unwrap();
        assert_eq!(
            lowered.manifest,
            Some(Manifest {
                buffers: vec![
                    Binding {
                        slot: 0,
                        elem: Ty::U32,
                        access: Access::Read
                    },
                    Binding {
                        slot: 1,
                        elem: Ty::U32,
                        access: Access::ReadWrite
                    },
                ],
                status: true,
            })
        );
        let (wgsl, _) = common::wgsl_roundtrip(&lowered.module);
        let input = words(881, N);
        let mut buffers = BTreeMap::from([(0, input.clone()), (1, vec![SENTINEL; N + 1])]);
        let mut expected = input;
        expected.push(SENTINEL);
        assert_eq!(
            interpret(&lowered.module, lowered.root, &buffers)[&1],
            expected
        );
        assert_eq!(run_on_gpu(&wgsl, &buffers, 1, true).0, expected);
        buffers.insert(1, vec![SENTINEL; N - 1]);
        let result = device::run_stage(&wgsl, &buffers, 1, WORKGROUPS as u32, true);
        assert_eq!(result.status, Some(0x32));
    });
}

#[test]
fn generated_stage_rejects_missing_rights() {
    let source = read_fixture("generated_stage.fe");
    for (before, after, code) in [
        ("dst: mut WriteBuffer", "dst: WriteBuffer", "8-0066"),
        ("src: ReadBuffer<0", "src: ReadBuffer<2", "8-0036"),
        ("at: Invocation, ", "", "8-0012"),
    ] {
        let changed = source.replacen(before, after, 1);
        assert_ne!(changed, source);
        let report = diagnostics_for("generated_stage.fe", &changed, Target::Gpu);
        assert!(report.contains(code), "{report}");
        assert_eq!(report.matches("error[").count(), 1, "{report}");
    }
}
