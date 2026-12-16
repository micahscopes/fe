//! Step 4 NTT compute stage verification and Transform-to-GPU lowering checks:
//! 1. Corelib analyzes cleanly under `Target::Gpu` (proving the `StackBuffer` fix in `core::ptr`).
//! 2. Generic `trait Field` / `Fp<17>` + `field_pow` (`ntt_stage_f17`) and monomorphic `u32`
//!    control (`ntt_stage_f17_mono`) lower, validate with Naga, and execute full Stockham NTTs
//!    for both `N = 8` (3 stages, primitive root 9) and `N = 16` (4 stages, primitive root 3)
//!    over `F_17` with 0 mismatches against an independent O(N^2) Rust DFT oracle in both the
//!    GIR interpreter and the Vulkan GPU adapter (`llvmpipe`).
//! 3. GPU lowering rejects the `Pair32` buffer element and the GIR interpreter executes
//!    an annotated range loop and a closure call.

mod common;

use ::common::InputDb;
use ::common::compilation::Target;
use ::common::stdlib::HasBuiltinCore;
use common::rng::Rng;
use common::{device, find_func, naga_roundtrip, with_fixture, with_source};
use driver::DriverDataBase;
use fe_gpu::gir::{Access, Binding, Manifest, Module, Ty, Val};
use fe_gpu::interp::{Dispatch, StageState, run, run_dispatch};
use fe_gpu::lower::{Options, lower_function, lower_function_with};
use salsa::Setter;
use std::collections::BTreeMap;

const WORKGROUP: usize = 64;
const F17_P: u32 = 17;
const F17_ROOT_8: u32 = 9; // 3^2 mod 17, primitive 8th root of unity
const F17_ROOT_16: u32 = 3; // primitive 16th root of unity in F_17
const SENTINEL: u32 = 0xDEAD_BEEF;

fn mod_pow(mut base: u64, mut exp: u64, m: u64) -> u64 {
    let mut acc = 1u64 % m;
    base %= m;
    while exp > 0 {
        if (exp & 1) == 1 {
            acc = (acc * base) % m;
        }
        base = (base * base) % m;
        exp >>= 1;
    }
    acc
}

/// Independent O(N^2) DFT oracle over F_p: X[k] = sum_n (x[n] % p) * root^(n * k) mod p.
fn dft_oracle(input: &[u32], p: u32, root: u32) -> Vec<u32> {
    let n = input.len();
    let p64 = p as u64;
    let r64 = root as u64;
    (0..n)
        .map(|k| {
            let mut sum = 0u64;
            for (i, &x) in input.iter().enumerate() {
                let w = mod_pow(r64, (i * k) as u64, p64);
                sum = (sum + (x as u64 % p64) * w) % p64;
            }
            sum as u32
        })
        .collect()
}

fn mismatches(got: &[u32], want: &[u32]) -> usize {
    got.len().abs_diff(want.len()) + got.iter().zip(want).filter(|(a, b)| a != b).count()
}

fn stockham_schedule(n: usize, root: u32) -> Vec<[u32; 4]> {
    assert!(n.is_power_of_two() && n >= 2);
    let half_n = n / 2;
    let stages = n.trailing_zeros();
    (0..stages)
        .map(|s| {
            let half = 1usize << s;
            let twiddle_step = half_n / half;
            [half as u32, twiddle_step as u32, half_n as u32, root]
        })
        .collect()
}

fn run_stockham_interp(module: &Module, root_fn: usize, input: &[u32], n_root: u32) -> Vec<u32> {
    let n = input.len();
    let schedule = stockham_schedule(n, n_root);
    let threads = (n / 2).div_ceil(WORKGROUP).max(1) * WORKGROUP;
    let mut cur = input.to_vec();
    for (stage_idx, params) in schedule.into_iter().enumerate() {
        let buffers = BTreeMap::from([
            (0u32, cur),
            (1u32, vec![SENTINEL; n]),
            (2u32, params.to_vec()),
        ]);
        let mut state = StageState {
            buffers,
            global_x: 0,
        };
        let outcome = run_dispatch(module, root_fn, &mut state, threads as u32)
            .unwrap_or_else(|e| panic!("interpreter stage {stage_idx}: {e}"));
        assert_eq!(
            outcome,
            Dispatch::Completed,
            "interpreter stage {stage_idx} faulted: {outcome:?}"
        );
        cur = state.buffers.remove(&1).expect("slot 1 output");
    }
    cur
}

fn run_stockham_gpu(
    wgsl: &str,
    status: bool,
    input: &[u32],
    n_root: u32,
) -> (Vec<u32>, String, f64) {
    let n = input.len();
    let schedule = stockham_schedule(n, n_root);
    let workgroups = (n / 2).div_ceil(WORKGROUP).max(1) as u32;
    let mut cur = input.to_vec();
    let mut adapter = String::new();
    let mut total_pipeline_ms = 0.0;
    for (stage_idx, params) in schedule.into_iter().enumerate() {
        let buffers = BTreeMap::from([
            (0u32, cur),
            (1u32, vec![SENTINEL; n]),
            (2u32, params.to_vec()),
        ]);
        let run = device::run_stage(wgsl, &buffers, 1, workgroups, status);
        if let Some(code) = run.status {
            assert_eq!(code, 0, "gpu stage {stage_idx} reported fault code {code}");
        }
        adapter = run.adapter;
        total_pipeline_ms += run.pipeline_ms;
        cur = run.output;
    }
    (cur, adapter, total_pipeline_ms)
}

fn random_f17_vec(rng: &mut Rng, n: usize) -> Vec<u32> {
    (0..n).map(|_| rng.below(F17_P)).collect()
}

fn verify_ntt_entry(entry_name: &str) {
    with_fixture("ntt_stage.fe", |db, top_mod| {
        let func = find_func(db, top_mod, entry_name)
            .unwrap_or_else(|| panic!("missing fixture function `{entry_name}`"));
        let lowered = lower_function_with(db, func, Options::default())
            .unwrap_or_else(|e| panic!("lowering `{entry_name}` failed: {e}"));
        let manifest = lowered.manifest.clone().expect("stage manifest");
        assert_eq!(
            manifest,
            Manifest {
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
                    Binding {
                        slot: 2,
                        elem: Ty::U32,
                        access: Access::Read
                    },
                ],
                status: true,
            }
        );

        let own = fe_gpu::wgsl::print_module(&lowered.module)
            .unwrap_or_else(|e| panic!("print `{entry_name}` failed: {e}"));
        let naga_text =
            naga_roundtrip(&own).unwrap_or_else(|e| panic!("naga rejected `{entry_name}`:\n{e}"));

        if let Some(out_dir) = common::out_dir() {
            let wgsl_dir = out_dir.join("wgsl");
            std::fs::create_dir_all(&wgsl_dir).expect("create wgsl dir");
            std::fs::write(wgsl_dir.join(format!("{entry_name}.wgsl")), &own)
                .expect("write own wgsl");
            std::fs::write(wgsl_dir.join(format!("{entry_name}.naga.wgsl")), &naga_text)
                .expect("write naga wgsl");
        }

        println!(
            "NTT_WGSL {} own_bytes={} naga_bytes={} functions={} statements={} bindings={} status_binding={}",
            entry_name,
            own.len(),
            naga_text.len(),
            lowered.module.functions.len(),
            lowered.module.statement_count(),
            manifest.buffers.len(),
            manifest.status as u8,
        );

        // N = 8 test vectors over F_17 (w = 9, 3 Stockham stages).
        type NttCase<'a> = (&'a str, Vec<u32>, Option<Vec<u32>>);
        let mut rng8 = Rng(0x1708_2026);
        let cases_n8: Vec<NttCase<'_>> = vec![
            (
                "impulse",
                vec![0, 1, 0, 0, 0, 0, 0, 0],
                Some(vec![1, 9, 13, 15, 16, 8, 4, 2]),
            ),
            (
                "ramp",
                vec![1, 2, 3, 4, 5, 6, 7, 8],
                Some(vec![2, 1, 12, 3, 13, 6, 14, 8]),
            ),
            ("unreduced", vec![0, 17, 18, 33, 100, 1000, 16, 34], None),
            ("rand_0", random_f17_vec(&mut rng8, 8), None),
            ("rand_1", random_f17_vec(&mut rng8, 8), None),
        ];

        let mut total_mismatches_interp_8 = 0usize;
        let mut total_mismatches_gpu_8 = 0usize;
        let mut adapter_name = String::new();
        for (label, input, pinned) in &cases_n8 {
            let want = dft_oracle(input, F17_P, F17_ROOT_8);
            if let Some(expected) = pinned {
                assert_eq!(&want, expected, "oracle sanity check for N=8 {label}");
            }
            let got_interp = run_stockham_interp(&lowered.module, lowered.root, input, F17_ROOT_8);
            let (got_gpu, adapter, pipeline_ms) =
                run_stockham_gpu(&own, manifest.status, input, F17_ROOT_8);
            adapter_name = adapter;
            let mi = mismatches(&got_interp, &want);
            let mg = mismatches(&got_gpu, &want);
            total_mismatches_interp_8 += mi;
            total_mismatches_gpu_8 += mg;
            println!(
                "NTT_CASE {} n=8 case={} interp_mismatches={} gpu_mismatches={} stages_pipeline_ms={:.2}",
                entry_name, label, mi, mg, pipeline_ms
            );
            assert_eq!(
                mi, 0,
                "{entry_name} N=8 {label}: interp={got_interp:?} want={want:?}"
            );
            assert_eq!(
                mg, 0,
                "{entry_name} N=8 {label}: gpu={got_gpu:?} want={want:?}"
            );
        }

        // N = 16 test vectors over F_17 (g = 3, 4 Stockham stages).
        let mut rng16 = Rng(0x1716_2026);
        let cases_n16: Vec<(&str, Vec<u32>)> = vec![
            (
                "impulse",
                vec![0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            ),
            ("ramp", (1..=16).collect()),
            ("rand_0", random_f17_vec(&mut rng16, 16)),
            ("rand_1", random_f17_vec(&mut rng16, 16)),
        ];

        let mut total_mismatches_interp_16 = 0usize;
        let mut total_mismatches_gpu_16 = 0usize;
        for (label, input) in &cases_n16 {
            let want = dft_oracle(input, F17_P, F17_ROOT_16);
            let got_interp = run_stockham_interp(&lowered.module, lowered.root, input, F17_ROOT_16);
            let (got_gpu, adapter, pipeline_ms) =
                run_stockham_gpu(&own, manifest.status, input, F17_ROOT_16);
            adapter_name = adapter;
            let mi = mismatches(&got_interp, &want);
            let mg = mismatches(&got_gpu, &want);
            total_mismatches_interp_16 += mi;
            total_mismatches_gpu_16 += mg;
            println!(
                "NTT_CASE {} n=16 case={} interp_mismatches={} gpu_mismatches={} stages_pipeline_ms={:.2}",
                entry_name, label, mi, mg, pipeline_ms
            );
            assert_eq!(
                mi, 0,
                "{entry_name} N=16 {label}: interp={got_interp:?} want={want:?}"
            );
            assert_eq!(
                mg, 0,
                "{entry_name} N=16 {label}: gpu={got_gpu:?} want={want:?}"
            );
        }

        println!(
            "NTTRUN {} adapter={} n8_cases={} n8_interp_mismatches={} n8_gpu_mismatches={} n16_cases={} n16_interp_mismatches={} n16_gpu_mismatches={}",
            entry_name,
            adapter_name,
            cases_n8.len(),
            total_mismatches_interp_8,
            total_mismatches_gpu_8,
            cases_n16.len(),
            total_mismatches_interp_16,
            total_mismatches_gpu_16,
        );
    });
}

#[test]
fn corelib_analyzes_cleanly_under_gpu_target() {
    let mut db = DriverDataBase::default();
    db.compilation_settings()
        .set_target(&mut db)
        .to(Target::Gpu);
    let core = db.builtin_core();
    let hir = db.run_on_ingot(core);
    let hir_text = hir.format_diags(&db);
    println!(
        "CORELIB_GPU hir_empty={} hir_errors={}",
        hir.is_empty(),
        hir.has_errors(&db)
    );
    assert!(hir.is_empty(), "core (Gpu) HIR diagnostics:\n{hir_text}");
    let mir = db.mir_diagnostics_for_ingot(core);
    let mir_text = db.format_complete_diagnostics(&mir);
    println!(
        "CORELIB_GPU mir_empty={} mir_count={}",
        mir.is_empty(),
        mir.len()
    );
    assert!(mir.is_empty(), "core (Gpu) MIR diagnostics:\n{mir_text}");
}

#[test]
fn ntt_stage_generic_field_matches_dft_oracle() {
    verify_ntt_entry("ntt_stage_f17");
}

#[test]
fn ntt_stage_monomorphic_control_matches_dft_oracle() {
    verify_ntt_entry("ntt_stage_f17_mono");
}

#[test]
fn transform_to_gpu_lowering_probes() {
    with_fixture("ntt_stage.fe", |db, top_mod| {
        let f_struct =
            find_func(db, top_mod, "refused_struct_buffer").expect("refused_struct_buffer");
        let err_struct = lower_function(db, f_struct)
            .err()
            .expect("refused_struct_buffer must fail lowering")
            .to_string();
        println!("NTT_REFUSED_STRUCT_BUFFER {err_struct}");
        assert!(err_struct.contains("Pair32"), "{err_struct}");
        assert!(
            err_struct.contains("not a supported buffer element type"),
            "{err_struct}"
        );

        for (name, expected) in [("annotated_range_sum", 33), ("closure_call", 6)] {
            let func = find_func(db, top_mod, name).unwrap_or_else(|| panic!("missing {name}"));
            let lowered = lower_function(db, func).unwrap_or_else(|err| panic!("{err}"));
            let output = run(&lowered.module, lowered.root, vec![Val::U32(5)])
                .unwrap_or_else(|err| panic!("{name}: {err}"));
            assert_eq!(output.ret, Some(Val::U32(expected)), "{name}");
        }
    });
}

#[test]
fn ntt_stage_checked_arithmetic_wgsl_size() {
    let source = r#"
use std::gpu::{Invocation, ReadBuffer, WriteBuffer}

const F17_P: u32 = 17

fn f17_add(_ a: u32, _ b: u32) -> u32 {
    let s: u32 = a + b
    if s >= F17_P { s - F17_P } else { s }
}

fn f17_sub(_ a: u32, _ b: u32) -> u32 {
    if a >= b { a - b } else { a + F17_P - b }
}

fn f17_mul(_ a: u32, _ b: u32) -> u32 {
    (a * b) % F17_P
}

fn f17_pow(_ base: u32, _ exp: usize) -> u32 {
    var acc: u32 = 1
    var b: u32 = base % F17_P
    var e: usize = exp
    while e > 0 {
        if (e & 1) == 1 {
            acc = f17_mul(acc, b)
        }
        b = f17_mul(b, b)
        e = e >> 1
    }
    acc
}

pub fn ntt_stage_f17_mono_checked() uses (
    at: Invocation,
    src: ReadBuffer<0, u32>,
    dst: mut WriteBuffer<1, u32>,
    params: ReadBuffer<2, u32>,
) {
    if params.len() < 4 {
        return
    }
    let half: usize = params.load(0) as usize
    let twiddle_step: usize = params.load(1) as usize
    let half_n: usize = params.load(2) as usize
    let root: u32 = params.load(3) % F17_P
    let lane: usize = at.global_x() as usize
    if half == 0 || lane >= half_n {
        return
    }
    let j: usize = lane % half
    let k: usize = lane / half
    let src_idx: usize = k * half + j
    let a: u32 = src.load(src_idx) % F17_P
    let b: u32 = src.load(src_idx + half_n) % F17_P
    let twiddle: u32 = f17_pow(root, j * twiddle_step)
    let t: u32 = f17_mul(b, twiddle)
    let dst_base: usize = 2 * k * half + j
    dst.store(dst_base, f17_add(a, t))
    dst.store(dst_base + half, f17_sub(a, t))
}
"#;
    with_source(
        "ntt_stage_checked.fe",
        source,
        Target::Gpu,
        |db, top_mod| {
            let f = find_func(db, top_mod, "ntt_stage_f17_mono_checked")
                .expect("ntt_stage_f17_mono_checked");
            let lowered = lower_function(db, f).unwrap_or_else(|e| panic!("{e}"));
            let own = fe_gpu::wgsl::print_module(&lowered.module).expect("print");
            let naga_text = naga_roundtrip(&own).unwrap_or_else(|e| panic!("naga:\n{e}"));
            if let Some(out_dir) = common::out_dir() {
                let wgsl_dir = out_dir.join("wgsl");
                std::fs::create_dir_all(&wgsl_dir).expect("create wgsl dir");
                std::fs::write(wgsl_dir.join("ntt_stage_f17_mono_checked.wgsl"), &own)
                    .expect("write checked wgsl");
            }
            let ramp = vec![1, 2, 3, 4, 5, 6, 7, 8];
            let got = run_stockham_interp(&lowered.module, lowered.root, &ramp, F17_ROOT_8);
            assert_eq!(got, dft_oracle(&ramp, F17_P, F17_ROOT_8));
            println!(
                "NTT_WGSL ntt_stage_f17_mono_checked own_bytes={} naga_bytes={} functions={} statements={}",
                own.len(),
                naga_text.len(),
                lowered.module.functions.len(),
                lowered.module.statement_count(),
            );
        },
    );
}
