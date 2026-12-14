mod common;

use ::common::compilation::Target;
use common::{device, find_func, wgsl_roundtrip, with_source};
use fe_gpu::gir::{FaultKind, Stmt};
use fe_gpu::interp::{Dispatch, StageState, run_dispatch};
use fe_gpu::lower::{Options, lower_function, lower_function_with, lower_scalar_kernel_with};
use std::collections::BTreeMap;

const SOURCE: &str = r#"
use std::gpu::{Invocation, ReadBuffer, WriteBuffer}

fn divide(_ d: u32) -> u32 { 8 / d }
fn increment(_ n: u32) -> u32 { n + 1 }
fn combine(_ a: u32, _ b: u32) -> u32 { a | b }
fn mask(_ x: u32) -> u32 { x & 7 }

fn masked(_ d: u32) -> u32 { mask(divide(d)) }

fn write_value(_ value: u32) -> u32 uses (dst: mut WriteBuffer<1, u32>) {
    dst.store(1, value)
    value
}

fn forward_write(_ value: u32) -> u32 uses (dst: mut WriteBuffer<1, u32>) {
    write_value(value)
}

fn branch(_ d: u32) uses (dst: mut WriteBuffer<1, u32>) {
    if divide(d) == 0 {
        dst.store(1, 7)
    } else {
        dst.store(1, 9)
    }
}

fn repeated(_ d: u32) -> [u32; 2] { [divide(d); 2] }

// A block index bypasses the frontend's literal bounds diagnostic while
// leaving a literal for GPU lowering. The GIR assertions check for bare faults.
fn call_before_bounds(_ d: u32) -> u32 {
    let xs: [u32; 2] = [1, 2]
    combine(divide(d), xs[{
        let _: usize = 0
        5
    }])
}

fn bounds_before_call(_ d: u32) -> u32 {
    let xs: [u32; 2] = [1, 2]
    combine(xs[{
        let _: usize = 0
        5
    }], divide(d))
}

fn divide_by_two(_ n: u32) -> u32 { n / 2 }
fn divide_by_zero(_ n: u32) -> u32 { n / 0 }

fn wait_for_nonzero(_ x: u32) -> u32 {
    while x == 0 {}
    x
}
fn wait_indirect(_ x: u32) -> u32 { wait_for_nonzero(x) }
fn fault_then_wait(_ d: u32) -> u32 { wait_indirect(divide(d)) }
fn wait_between_fault_and_use(_ d: u32, _ x: u32) -> u32 {
    combine(divide(d), wait_indirect(x))
}
fn wait_then_fault(_ d: u32, _ x: u32) -> u32 {
    combine(wait_indirect(x), 8 / d)
}

fn scalar(_ d: u32) -> u32 { divide(d) | 1 }

pub fn loop_partial_stores() uses (
    at: Invocation,
    src: ReadBuffer<0, u32>,
    dst: mut WriteBuffer<1, u32>,
) {
    if at.global_x() == 0 {
        for i in 0..3 {
            dst.store(i, divide(src.load(i)))
        }
        dst.store(3, 99)
    }
}

fn divide_by_neg_one(_ a: i32) -> i32 { a / -1 }

pub fn signed_division() uses (
    at: Invocation,
    src: ReadBuffer<0, i32>,
    dst: mut WriteBuffer<1, i32>,
) {
    if at.global_x() == 0 {
        dst.store(0, divide_by_neg_one(src.load(0)))
    }
}

pub fn main() uses (
    at: Invocation,
    src: ReadBuffer<0, u32>,
    dst: mut WriteBuffer<1, u32>,
) {
    if at.global_x() == 0 {
        let d = src.load(0)
        let n = src.load(1)
        let mode = src.load(2)
        dst.store(0, 42)
        if mode == 0 {
            dst.store(2, combine(divide(d), increment(n)))
        } else if mode == 1 {
            dst.store(2, combine(increment(n), divide(d)))
        } else if mode == 2 {
            dst.store(2, divide(increment(n)))
        } else if mode == 3 {
            dst.store(2, combine(mask(divide(d)), n + 1))
        } else if mode == 4 {
            dst.store(2, forward_write(divide(d)))
        } else if mode == 5 {
            dst.store(2, combine(divide(d), forward_write(n)))
        } else if mode == 6 {
            branch(d)
            dst.store(2, masked(d))
        } else if mode == 7 {
            dst.store(n as usize, divide(d))
        } else if mode == 8 {
            let pair = repeated(d)
            dst.store(2, combine(pair[0], pair[1]))
        } else if mode == 9 {
            dst.store(2, call_before_bounds(d))
        } else if mode == 10 {
            dst.store(2, bounds_before_call(d))
        } else if mode == 11 {
            dst.store(2, divide_by_two(d))
        } else {
            dst.store(2, divide_by_zero(d))
        }
        dst.store(3, 99)
    }
}
"#;

fn function_body<'a>(wgsl: &'a str, name: &str) -> &'a str {
    let (_, tail) = wgsl.split_once(&format!("fn {name}(")).unwrap();
    tail.split_once("\n}").unwrap().0
}

#[test]
fn forward_faults() {
    use FaultKind::{DivisionByZero, IndexOutOfBounds, Overflow};

    with_source("forward_faults.fe", SOURCE, Target::Gpu, |db, top_mod| {
        let main = find_func(db, top_mod, "main").unwrap();
        let lowered = lower_function(db, main).unwrap_or_else(|why| panic!("{why}"));
        assert!(lowered.manifest.as_ref().unwrap().status);
        let (wgsl, _) = wgsl_roundtrip(&lowered.module);
        let body = |name: &str| function_body(&wgsl, name);
        assert!(body("masked").contains("return mask(divide("), "{wgsl}");
        assert!(body("branch").contains("let cond = divide("), "{wgsl}");
        assert_eq!(body("repeated").matches("divide(").count(), 1, "{wgsl}");
        assert!(body("repeated").contains("if fault != 0u"), "{wgsl}");
        assert!(body("divide_by_two").contains("/ 2u"), "{wgsl}");
        assert!(!body("divide_by_two").contains("if "), "{wgsl}");
        assert!(body("divide_by_zero").contains("fault = 18u"), "{wgsl}");

        const S: u32 = 0xDEAD_BEEF;
        for (input, fault, middle) in [
            ([0, u32::MAX, 0], Some(DivisionByZero), [S, S]),
            ([0, u32::MAX, 1], Some(Overflow), [S, S]),
            ([2, u32::MAX, 0], Some(Overflow), [S, S]),
            ([0, 2, 1], Some(DivisionByZero), [S, S]),
            ([2, 2, 0], None, [S, 7]),
            ([2, 2, 1], None, [S, 7]),
            ([0, u32::MAX, 2], Some(Overflow), [S, S]),
            ([0, 1, 2], None, [S, 4]),
            ([0, u32::MAX, 3], Some(DivisionByZero), [S, S]),
            ([2, u32::MAX, 3], Some(Overflow), [S, S]),
            ([2, 2, 3], None, [S, 7]),
            ([0, 2, 4], Some(DivisionByZero), [S, S]),
            ([2, 2, 4], None, [4, 4]),
            ([0, 2, 5], Some(DivisionByZero), [S, S]),
            ([2, 2, 5], None, [2, 6]),
            ([0, 2, 6], Some(DivisionByZero), [S, S]),
            ([2, 2, 6], None, [9, 4]),
            ([9, 2, 6], None, [7, 0]),
            ([0, u32::MAX, 7], Some(DivisionByZero), [S, S]),
            ([2, u32::MAX, 7], Some(IndexOutOfBounds), [S, S]),
            ([2, 2, 7], None, [S, 4]),
            ([0, 2, 8], Some(DivisionByZero), [S, S]),
            ([2, 2, 8], None, [S, 4]),
            ([0, 2, 9], Some(DivisionByZero), [S, S]),
            ([0, 2, 10], Some(IndexOutOfBounds), [S, S]),
            ([8, 2, 11], None, [S, 4]),
            ([8, 2, 12], Some(DivisionByZero), [S, S]),
        ] {
            let want = [
                42,
                middle[0],
                middle[1],
                if fault.is_some() { S } else { 99 },
                S,
            ];
            let buffers = BTreeMap::from([(0, input.to_vec()), (1, vec![S; want.len()])]);
            let mut state = StageState {
                buffers: buffers.clone(),
                global_x: 0,
            };
            let outcome = run_dispatch(&lowered.module, lowered.root, &mut state, 64).unwrap();
            let expected = fault.map_or(Dispatch::Completed, |kind| Dispatch::Faulted {
                code: kind.code(),
                invocation: 0,
            });
            let gpu = device::run_stage(&wgsl, &buffers, 1, 1, true);
            assert!(
                gpu.adapter.to_ascii_lowercase().contains("llvmpipe"),
                "expected llvmpipe, got {}",
                gpu.adapter
            );
            if input[2] >= 9 {
                eprintln!("{input:?}: GIR {outcome:?}, llvmpipe {:?}", gpu.status);
            }
            assert_eq!(
                (outcome, gpu.status),
                (expected, Some(fault.map_or(0, FaultKind::code))),
                "{input:?}"
            );
            assert_eq!(state.buffers[&1], want, "{input:?}");
            assert_eq!(gpu.output, want, "{input:?}");
        }
        for name in ["call_before_bounds", "bounds_before_call"] {
            let func = lowered
                .module
                .functions
                .iter()
                .find(|f| f.name == name)
                .unwrap();
            assert!(
                func.body.contains(&Stmt::Fault(IndexOutOfBounds.code())),
                "{func:#?}"
            );
        }

        // Inspect the checkpoints without dispatching any potentially nonterminating shader.
        let call_first = ["= divide(", "if fault != 0u", "= wait_indirect("];
        for (name, order) in [
            ("fault_then_wait", call_first.as_slice()),
            ("wait_between_fault_and_use", call_first.as_slice()),
            (
                "wait_then_fault",
                ["= wait_indirect(", "fault = 18u"].as_slice(),
            ),
        ] {
            let root = find_func(db, top_mod, name).unwrap();
            let lowered = lower_function(db, root).unwrap_or_else(|why| panic!("{why}"));
            let (wgsl, _) = wgsl_roundtrip(&lowered.module);
            let mut tail = function_body(&wgsl, name);
            for &step in order {
                let (_, rest) = tail
                    .split_once(step)
                    .unwrap_or_else(|| panic!("{name}: missing {step} in order\n{wgsl}"));
                tail = rest;
            }
            eprintln!("{name}: verified WGSL statement order {order:?}");
        }

        let scalar = find_func(db, top_mod, "scalar").unwrap();
        let scalar_buffers = BTreeMap::from([(0, vec![0, 2]), (1, vec![S; 2])]);
        for forward_temps in [false, true] {
            let options = Options {
                forward_temps,
                ..Options::default()
            };
            let lowered =
                lower_scalar_kernel_with(db, scalar, options).unwrap_or_else(|why| panic!("{why}"));
            let (wgsl, _) = wgsl_roundtrip(&lowered.module);
            assert_eq!(
                function_body(&wgsl, "scalar").contains("return divide("),
                forward_temps,
                "{wgsl}"
            );
            let gpu = device::run_stage(&wgsl, &scalar_buffers, 1, 1, true);
            assert!(
                gpu.adapter.to_ascii_lowercase().contains("llvmpipe"),
                "{}",
                gpu.adapter
            );
            eprintln!(
                "scalar with forwarding {forward_temps}: output {:?}, llvmpipe {:?}",
                gpu.output, gpu.status
            );
            assert_eq!(
                (gpu.output.as_slice(), gpu.status),
                ([S, 5].as_slice(), Some(DivisionByZero.code()))
            );

            for (name, input, want, fault) in [
                (
                    "loop_partial_stores",
                    [2, 1, 0].as_slice(),
                    [4, 8, S, S].as_slice(),
                    DivisionByZero,
                ),
                (
                    "signed_division",
                    [i32::MIN as u32].as_slice(),
                    [S].as_slice(),
                    Overflow,
                ),
            ] {
                let root = find_func(db, top_mod, name).unwrap();
                let lowered =
                    lower_function_with(db, root, options).unwrap_or_else(|why| panic!("{why}"));
                let (wgsl, _) = wgsl_roundtrip(&lowered.module);
                let buffers = BTreeMap::from([(0, input.to_vec()), (1, vec![S; want.len()])]);
                let mut state = StageState {
                    buffers: buffers.clone(),
                    global_x: 0,
                };
                let outcome = run_dispatch(&lowered.module, lowered.root, &mut state, 64).unwrap();
                let gpu = device::run_stage(&wgsl, &buffers, 1, 1, true);
                eprintln!(
                    "{name} with forwarding {forward_temps}: GIR {outcome:?}, output {:?}; {} status {:?}, output {:?}",
                    state.buffers[&1], gpu.adapter, gpu.status, gpu.output
                );
                assert_eq!(
                    (outcome, gpu.status),
                    (
                        Dispatch::Faulted {
                            code: fault.code(),
                            invocation: 0,
                        },
                        Some(fault.code()),
                    ),
                    "{name} with forwarding {forward_temps}"
                );
                assert_eq!(
                    state.buffers[&1], want,
                    "{name} with forwarding {forward_temps}"
                );
                assert_eq!(gpu.output, want, "{name} with forwarding {forward_temps}");
            }
        }
    });
}
