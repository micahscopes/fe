//! Compute stages that can fault, run three ways: on a wgpu adapter, in the GIR interpreter and
//! by an oracle written in Rust. A stage denotes either new buffer contents or a fault, so the
//! three must agree on whether a dispatch faults. They are not required to agree on which code
//! is reported when several invocations fault, and when a dispatch faults the buffers are not
//! compared. Each case prints
//! `FAULTRUN <name> device_fault=<0|1> interp_fault=<0|1> oracle_fault=<0|1> code_device=<n> mismatches=<n or na>`.
//!
//! The adapter is chosen by the environment variable `FE_GPU_ADAPTER` (case-insensitive substring
//! of the adapter name); the default is the first adapter wgpu enumerates.

mod common;

use common::rng::Rng;
use common::{device, find_func, naga_roundtrip, with_fixture};
use fe_gpu::gir::FaultKind;
use fe_gpu::interp::{Dispatch, StageState, run_dispatch};
use fe_gpu::lower::{Options, lower_function, lower_function_with};
use std::collections::BTreeMap;

const WORKGROUP: usize = 64;
/// Not a multiple of the workgroup size, and one workgroup more than the elements need, so that
/// some invocations lie past the end of every buffer.
const N: usize = 1037;
const WORKGROUPS: usize = N.div_ceil(WORKGROUP) + 1;
const THREADS: usize = WORKGROUPS * WORKGROUP;
const SENTINEL: u32 = 0xDEAD_BEEF;

/// A buffer for the output slot: a sentinel in every word, so an invocation that writes past
/// the end of the input is visible.
fn out_buf() -> Vec<u32> {
    vec![SENTINEL; THREADS]
}

/// What the oracle says a dispatch does: the contents of the output buffer, or the kind of the
/// fault. Every case here faults with one kind only.
type Oracle = Result<Vec<u32>, FaultKind>;

struct Case {
    name: &'static str,
    buffers: BTreeMap<u32, Vec<u32>>,
    output: u32,
    oracle: Oracle,
}

/// The oracle of a stage that maps each element of `n` positions to one output word.
fn oracle_of(n: usize, f: impl Fn(usize) -> Result<u32, FaultKind>) -> Oracle {
    let mut want = out_buf();
    for (i, slot) in want.iter_mut().enumerate().take(n) {
        *slot = f(i)?;
    }
    Ok(want)
}

/// A stage reading slot 0 and writing slot 1, element by element.
fn unary(name: &'static str, src: Vec<u32>, f: impl Fn(u32) -> Result<u32, FaultKind>) -> Case {
    let oracle = oracle_of(src.len(), |i| f(src[i]));
    Case {
        name,
        buffers: BTreeMap::from([(0, src), (1, out_buf())]),
        output: 1,
        oracle,
    }
}

/// A stage reading slots 0 and 1 and writing slot 2, element by element.
fn binary(
    name: &'static str,
    a: Vec<u32>,
    b: Vec<u32>,
    f: impl Fn(u32, u32) -> Result<u32, FaultKind>,
) -> Case {
    let oracle = oracle_of(a.len(), |i| f(a[i], b[i]));
    Case {
        name,
        buffers: BTreeMap::from([(0, a), (1, b), (2, out_buf())]),
        output: 2,
        oracle,
    }
}

fn overflow(v: Option<u32>) -> Result<u32, FaultKind> {
    v.ok_or(FaultKind::Overflow)
}

/// Pseudo-random words below `bound` (the whole range if it is 0).
fn words(seed: u64, bound: u32) -> Vec<u32> {
    let mut rng = Rng(seed);
    (0..N)
        .map(|_| {
            if bound == 0 {
                rng.next_u32()
            } else {
                rng.below(bound)
            }
        })
        .collect()
}

/// `a` and `b` with the pair `(x, y)` put at position `at`.
fn put(a: &[u32], b: &[u32], at: usize, x: i32, y: i32) -> (Vec<u32>, Vec<u32>) {
    let (mut a, mut b) = (a.to_vec(), b.to_vec());
    a[at] = x as u32;
    b[at] = y as u32;
    (a, b)
}

fn signed(w: &[i32]) -> Vec<u32> {
    w.iter().map(|x| *x as u32).collect()
}

/// `n` pseudo-random signed words that include the given edge pairs at the start.
fn signed_pairs(
    seed: u64,
    edges: &[(i32, i32)],
    keep: impl Fn(i32, i32) -> bool,
) -> (Vec<u32>, Vec<u32>) {
    let mut rng = Rng(seed);
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for &(x, y) in edges {
        a.push(x);
        b.push(y);
    }
    while a.len() < N {
        let x = if rng.below(2) == 0 {
            rng.next_u32() as i32
        } else {
            rng.below(1 << 20) as i32 - (1 << 19)
        };
        let y = if rng.below(2) == 0 {
            rng.next_u32() as i32
        } else {
            rng.below(1 << 10) as i32 - (1 << 9)
        };
        if keep(x, y) {
            a.push(x);
            b.push(y);
        }
    }
    (signed(&a), signed(&b))
}

// ----- running a case -----

/// Lower `entry` of `fixture` once, print it, and run every case of it.
fn run_cases(fixture: &str, entry: &str, cases: Vec<Case>) {
    with_fixture(fixture, |db, top_mod| {
        let main = find_func(db, top_mod, entry).unwrap_or_else(|| panic!("no entry `{entry}`"));
        let lowered =
            lower_function_with(db, main, Options::default()).unwrap_or_else(|e| panic!("{e}"));
        let manifest = lowered.manifest.clone().expect("a stage has a manifest");
        let text = fe_gpu::wgsl::print_module(&lowered.module)
            .unwrap_or_else(|e| panic!("print failed: {e}"));
        naga_roundtrip(&text).unwrap_or_else(|e| panic!("naga rejected:\n{e}"));
        let stem = fixture.trim_end_matches(".fe");
        if let Some(out_dir) = common::out_dir() {
            let wgsl_dir = out_dir.join("wgsl");
            std::fs::create_dir_all(&wgsl_dir).expect("create the wgsl directory");
            std::fs::write(wgsl_dir.join(format!("{stem}.{entry}.wgsl")), &text)
                .expect("write wgsl");
        }
        println!(
            "WGSL {stem}.{entry} status_binding={}\n{text}",
            manifest.status as u8
        );
        assert_eq!(
            manifest.status,
            text.contains("@group(1) @binding(0)"),
            "{text}"
        );
        assert_eq!(manifest.status, lowered.module.may_fault()[lowered.root]);
        for case in cases {
            let slots: Vec<u32> = manifest.buffers.iter().map(|b| b.slot).collect();
            assert_eq!(
                slots,
                case.buffers.keys().copied().collect::<Vec<_>>(),
                "{}",
                case.name
            );

            let mut state = StageState {
                buffers: case.buffers.clone(),
                global_x: 0,
            };
            let dispatch = run_dispatch(&lowered.module, lowered.root, &mut state, THREADS as u32)
                .unwrap_or_else(|e| panic!("{}: interpreter: {e}", case.name));
            let device_run = device::run_stage(
                &text,
                &case.buffers,
                case.output,
                WORKGROUPS as u32,
                manifest.status,
            );
            let code_device = device_run.status.unwrap_or(0);
            let device_fault = code_device != 0;
            let interp_fault = dispatch.faulted();
            let oracle_fault = case.oracle.is_err();
            let mismatches = match &case.oracle {
                Ok(want) if !device_fault && !interp_fault => {
                    let wrong = |got: &[u32]| {
                        got.len().abs_diff(want.len())
                            + got.iter().zip(want).filter(|(a, b)| a != b).count()
                    };
                    (wrong(&device_run.output) + wrong(&state.buffers[&case.output])).to_string()
                }
                _ => "na".to_string(),
            };
            println!(
                "FAULTRUN {} device_fault={} interp_fault={} oracle_fault={} code_device={} mismatches={}",
                case.name,
                device_fault as u8,
                interp_fault as u8,
                oracle_fault as u8,
                code_device,
                mismatches
            );
            assert_eq!(
                interp_fault, oracle_fault,
                "{}: interpreter vs oracle",
                case.name
            );
            assert_eq!(
                device_fault, oracle_fault,
                "{}: device vs oracle",
                case.name
            );
            if let Err(kind) = &case.oracle {
                // Each case faults with one kind only, so the codes are comparable here.
                assert_eq!(
                    code_device,
                    kind.code(),
                    "{}: code of the device",
                    case.name
                );
                assert!(
                    matches!(dispatch, Dispatch::Faulted { code, .. } if code == kind.code()),
                    "{}: code of the interpreter: {dispatch:?}",
                    case.name
                );
            } else {
                assert_eq!(mismatches, "0", "{}", case.name);
            }
        }
    });
}

// ----- the stages -----

fn without_max(w: Vec<u32>) -> Vec<u32> {
    w.into_iter()
        .map(|x| if x == u32::MAX { x - 1 } else { x })
        .collect()
}

/// F1: `src[i] + 1` with the checked default.
#[test]
fn f1_checked_add_one() {
    let ok = without_max(words(0xfa17_1001, 0));
    let mut near = ok.clone();
    near[10] = u32::MAX - 1;
    let mut bad = ok.clone();
    bad[700] = u32::MAX;
    let add = |x: u32| overflow(x.checked_add(1));
    run_cases(
        "fault_add_one.fe",
        "main",
        vec![
            unary("F1_add_one_ok", ok, add),
            unary("F1_add_one_max_minus_1", near, add),
            unary("F1_add_one_max_faults", bad, add),
        ],
    );
}

/// F2: `x * x`; 65535 is the last input that does not overflow.
#[test]
fn f2_checked_mul() {
    let mut below = words(0xfa17_1002, 65536);
    below[0] = 65535;
    below[1] = 0;
    below[2] = 1;
    below[N - 1] = 65535;
    let mut bad = below.clone();
    bad[500] = 65536;
    let mut bad_big = below.clone();
    bad_big[3] = u32::MAX;
    let square = |x: u32| overflow(x.checked_mul(x));
    run_cases(
        "fault_mul.fe",
        "main",
        vec![
            unary("F2_mul_below_65536", below, square),
            unary("F2_mul_65536_faults", bad, square),
            unary("F2_mul_max_faults", bad_big, square),
        ],
    );
}

/// F3: division under `#[arithmetic(unchecked)]`.
#[test]
fn f3_division() {
    let a = words(0xfa17_1003, 0);
    let b: Vec<u32> = words(0xfa17_1004, 0)
        .into_iter()
        .map(|x| x.max(1))
        .collect();
    let mut zero = b.clone();
    zero[300] = 0;
    let mut last_zero = b.clone();
    last_zero[N - 1] = 0;
    let div = |x: u32, y: u32| x.checked_div(y).ok_or(FaultKind::DivisionByZero);
    run_cases(
        "fault_div.fe",
        "main",
        vec![
            binary("F3_div_ok", a.clone(), b, div),
            binary("F3_div_zero_faults", a.clone(), zero, div),
            binary("F3_div_last_zero_faults", a, last_zero, div),
        ],
    );
}

/// F4: an index into a fixed local array, taken from `src[i] % 5`.
#[test]
fn f4_array_index() {
    let table = [10u32, 20, 30, 40];
    let ok: Vec<u32> = words(0xfa17_1005, 1 << 20)
        .into_iter()
        .map(|x| if x % 5 == 4 { x + 1 } else { x })
        .collect();
    let mut bad = ok.clone();
    bad[900] = 9;
    let mut bad_first = ok.clone();
    bad_first[0] = 4;
    let at = move |x: u32| {
        table
            .get((x % 5) as usize)
            .copied()
            .ok_or(FaultKind::IndexOutOfBounds)
    };
    run_cases(
        "fault_array_index.fe",
        "main",
        vec![
            unary("F4_index_ok", ok, at),
            unary("F4_index_4_mod_5_faults", bad, at),
            unary("F4_index_first_faults", bad_first, at),
        ],
    );
}

/// F5: a load one past the invocation's position.
#[test]
fn f5_load_past_the_end() {
    let src = words(0xfa17_1006, 0);
    let past = Case {
        name: "F5_load_next_faults",
        buffers: BTreeMap::from([(0, src.clone()), (1, out_buf())]),
        output: 1,
        // The invocation at N - 1 loads element N.
        oracle: Err(FaultKind::IndexOutOfBounds),
    };
    run_cases("fault_load_past_end.fe", "load_next", vec![past]);
    let mut want = out_buf();
    want[..N - 1].copy_from_slice(&src[1..N]);
    let guarded = Case {
        name: "F5_load_next_guarded",
        buffers: BTreeMap::from([(0, src), (1, out_buf())]),
        output: 1,
        oracle: Ok(want),
    };
    run_cases("fault_load_past_end.fe", "load_next_guarded", vec![guarded]);
}

/// F6: the fault is raised in a loop of a helper two calls below the entry.
#[test]
fn f6_fault_in_a_helper_loop() {
    let ok = words(0xfa17_1007, 1626);
    let mut edge = ok.clone();
    edge[5] = 1625;
    edge[6] = 0;
    edge[7] = 1;
    let mut bad = edge.clone();
    bad[400] = 1626;
    let f = |x: u32| overflow(x.checked_pow(3).and_then(|v| v.checked_add(1)));
    run_cases(
        "fault_helper_loop.fe",
        "main",
        vec![
            unary("F6_helper_loop_ok", edge, f),
            unary("F6_helper_loop_1626_faults", bad, f),
        ],
    );
}

/// F7: checked subtraction on `i32` buffers, with boundaries at `i32::MIN` and `i32::MAX`.
#[test]
fn f7_signed_subtraction() {
    // Pairs whose difference fits, at and near the boundaries.
    let edges = [
        (i32::MIN, 0),
        (i32::MIN + 1, 1),
        (i32::MAX, 0),
        (i32::MAX, i32::MAX),
        (i32::MIN, i32::MIN),
        (0, i32::MAX),
        (-1, i32::MAX),
        (0, i32::MIN + 1),
        (-1, -1),
        (-2, i32::MIN),
        (5, -7),
    ];
    let (a, b) = signed_pairs(0xfa17_1008, &edges, |x, y| x.checked_sub(y).is_some());
    let sub = |x: u32, y: u32| overflow((x as i32).checked_sub(y as i32).map(|v| v as u32));
    let (a1, b1) = put(&a, &b, 600, i32::MIN, 1);
    let (a2, b2) = put(&a, &b, 601, 0, i32::MIN);
    let (a3, b3) = put(&a, &b, 602, i32::MAX, -1);
    let (a4, b4) = put(&a, &b, 603, i32::MIN + 1, 2);
    run_cases(
        "fault_sub_i32.fe",
        "main",
        vec![
            binary("F7_sub_i32_boundaries_ok", a.clone(), b.clone(), sub),
            binary("F7_sub_i32_min_minus_1_faults", a1, b1, sub),
            binary("F7_sub_i32_0_minus_min_faults", a2, b2, sub),
            binary("F7_sub_i32_max_minus_neg1_faults", a3, b3, sub),
            binary("F7_sub_i32_min_plus_1_minus_2_faults", a4, b4, sub),
        ],
    );
}

/// F8: signed multiplication. The edges include the products that just fit and just do not.
#[test]
fn f8_signed_multiplication() {
    let edges = [
        (i32::MIN, 1),
        (1, i32::MIN),
        (i32::MIN, 0),
        (0, i32::MIN),
        (-1, i32::MAX),
        (i32::MAX, -1),
        (46340, 46340),
        (-46340, 46340),
        (32768, -65536),
        (-32768, 65535),
        (65536, -32768),
        (-1, -1),
        (i32::MIN + 1, -1),
    ];
    let (a, b) = signed_pairs(0xfa17_1009, &edges, |x, y| x.checked_mul(y).is_some());
    let mul = |x: u32, y: u32| overflow((x as i32).checked_mul(y as i32).map(|v| v as u32));
    let cases = [
        ("F8_mul_i32_min_times_neg1_faults", i32::MIN, -1),
        ("F8_mul_i32_neg1_times_min_faults", -1, i32::MIN),
        ("F8_mul_i32_46341_squared_faults", 46341, 46341),
        ("F8_mul_i32_65536_times_32768_faults", 65536, 32768),
        ("F8_mul_i32_max_times_2_faults", i32::MAX, 2),
        ("F8_mul_i32_min_times_2_faults", i32::MIN, 2),
        ("F8_mul_i32_neg_65537_times_32768_faults", -65537, 32768),
    ];
    let mut all = vec![binary(
        "F8_mul_i32_boundaries_ok",
        a.clone(),
        b.clone(),
        mul,
    )];
    for (name, x, y) in cases {
        let (a, b) = put(&a, &b, 777, x, y);
        all.push(binary(name, a, b, mul));
    }
    run_cases("fault_i32_ops.fe", "mul", all);
}

/// F9: signed division and remainder. Wrapping division gives `MIN` for `MIN / -1`; checked
/// division faults; the remainder of `MIN` and `-1` is 0; a zero divisor faults in every mode.
#[test]
fn f9_signed_division_and_remainder() {
    let zero = FaultKind::DivisionByZero;
    let edges = [
        (i32::MIN, -1),
        (i32::MIN, 1),
        (i32::MIN, 2),
        (i32::MIN, i32::MIN),
        (i32::MAX, -1),
        (-7, 2),
        (7, -2),
        (-7, -2),
        (0, -1),
        (1, -1),
        (i32::MIN + 1, -1),
    ];
    let (a, b) = signed_pairs(0xfa17_100a, &edges, |_, y| y != 0);
    let (az, bz) = put(&a, &b, 321, 17, 0);
    let (amz, bmz) = put(&a, &b, 322, i32::MIN, 0);
    let div_wrapping = |x: u32, y: u32| {
        if y == 0 {
            Err(zero)
        } else {
            Ok((x as i32).wrapping_div(y as i32) as u32)
        }
    };
    let div_checked = |x: u32, y: u32| {
        if y == 0 {
            Err(zero)
        } else {
            overflow((x as i32).checked_div(y as i32).map(|v| v as u32))
        }
    };
    let rem = |x: u32, y: u32| {
        if y == 0 {
            Err(zero)
        } else {
            Ok((x as i32).wrapping_rem(y as i32) as u32)
        }
    };
    run_cases(
        "fault_i32_ops.fe",
        "div_wrapping",
        vec![
            binary(
                "F9_div_wrapping_ok_min_by_neg1_is_min",
                a.clone(),
                b.clone(),
                div_wrapping,
            ),
            binary(
                "F9_div_wrapping_zero_faults",
                az.clone(),
                bz.clone(),
                div_wrapping,
            ),
            binary("F9_div_wrapping_min_by_zero_faults", amz, bmz, div_wrapping),
        ],
    );
    // Checked division: the same inputs fault on the first pair, `MIN / -1`.
    let (ac, bc) = signed_pairs(0xfa17_100b, &edges[1..], |x, y| {
        y != 0 && x.checked_div(y).is_some()
    });
    let (a_min, b_min) = put(&ac, &bc, 100, i32::MIN, -1);
    let (acz, bcz) = put(&ac, &bc, 321, 17, 0);
    run_cases(
        "fault_i32_ops.fe",
        "div_checked",
        vec![
            binary("F9_div_checked_ok", ac, bc, div_checked),
            binary(
                "F9_div_checked_min_by_neg1_faults",
                a_min,
                b_min,
                div_checked,
            ),
            binary("F9_div_checked_zero_faults", acz, bcz, div_checked),
        ],
    );
    run_cases(
        "fault_i32_ops.fe",
        "rem",
        vec![
            binary("F9_rem_ok_min_by_neg1_is_0", a, b, rem),
            binary("F9_rem_zero_faults", az, bz, rem),
        ],
    );
}

// ----- which stages have a status binding -----

/// A stage from which no fault is reachable has no status binding and no fault variable.
#[test]
fn stage_without_a_reachable_fault_has_no_status_binding() {
    with_fixture("fault_free.fe", |db, top_mod| {
        let main = find_func(db, top_mod, "main").expect("entry `main`");
        let lowered = lower_function(db, main).unwrap_or_else(|e| panic!("{e}"));
        let manifest = lowered.manifest.clone().expect("a stage has a manifest");
        assert!(!manifest.status);
        assert!(!lowered.module.has_fault());
        let text = fe_gpu::wgsl::print_module(&lowered.module).expect("print");
        naga_roundtrip(&text).unwrap_or_else(|e| panic!("naga rejected:\n{e}"));
        assert!(!text.contains("fault"), "{text}");
        assert!(!text.contains("@group(1)"), "{text}");
        println!("FAULTFREE fault_free status_binding=0\n{text}");
    });
}

/// The three stages that existed before faults had a defined result read and write buffers
/// through `load` and `store`. Those check their index against the length of the buffer, so a
/// fault is reachable from each of them. The tests do not decide that the guard `i < len`
/// makes the check redundant: that would be an analysis of ranges.
#[test]
fn existing_stages_have_a_status_binding_because_load_and_store_check_bounds() {
    for fixture in [
        "stage_add_one.fe",
        "stage_pair_sum.fe",
        "stage_prefix_window.fe",
    ] {
        with_fixture(fixture, |db, top_mod| {
            let main = find_func(db, top_mod, "main").expect("entry `main`");
            let lowered = lower_function(db, main).unwrap_or_else(|e| panic!("{e}"));
            let manifest = lowered.manifest.clone().expect("a stage has a manifest");
            let m = &lowered.module;
            // The root itself has no fault statement: what can fault is a callee.
            let root_has_own_fault = m.functions[lowered.root]
                .body
                .iter()
                .any(|s| matches!(s, fe_gpu::gir::Stmt::Fault(_)));
            let faulting: Vec<&str> = m
                .functions
                .iter()
                .zip(m.may_fault())
                .filter(|(_, may)| *may)
                .map(|(f, _)| f.name.as_str())
                .collect();
            println!(
                "STATUS {fixture} status_binding={} own_fault_in_root={} functions_that_can_fault={faulting:?}",
                manifest.status as u8, root_has_own_fault as u8
            );
            assert!(manifest.status, "{fixture}");
        });
    }
}
