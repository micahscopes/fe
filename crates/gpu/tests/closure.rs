mod common;

use ::common::compilation::Target;
use common::{device, find_func, wgsl_roundtrip, with_source};
use fe_gpu::gir::FaultKind;
use fe_gpu::interp::{Dispatch, StageState, run_dispatch};
use fe_gpu::lower::lower_function;
use std::collections::BTreeMap;

const SOURCE: &str = r#"
use core::ops::Mul
use std::gpu::{Invocation, ReadBuffer, WriteBuffer}

fn apply<F: Fn(u32) -> u32>(_ f: F, _ x: u32) -> u32 uses F::E {
    f(x)
}

fn forward<F: Fn(u32) -> u32>(_ f: F, _ x: u32) -> u32 uses F::E {
    apply(f, x)
}

fn apply_mut<F: FnMut(own u32) -> u32>(_ f: mut F, _ x: u32) -> u32 uses F::E {
    f(x)
}

fn with_capture(_ a: u32, _ b: u32, _ x: u32) -> u32 {
    let pair = (a, b)
    let combine = |v: u32| pair.0 * v + pair.1
    forward(combine, x)
}

fn apply_owned<K, F: Fn(own K) -> K>(_ f: F, _ x: own K) -> K uses F::E {
    f(x)
}

fn scale<K: Copy + Mul<Output = K>>(_ x: own K, _ c: own K) -> K {
    apply_owned(|v: own K| v * c, x)
}

fn square<K: Copy + Mul<Output = K>>(_ v: own K) -> K { v * v }

struct Point { x: u32, y: u32 }

fn append(_ state: mut u32, _ digit: u32) -> u32 {
    state = state * 10 + digit
    state
}

fn divide(_ n: u32) -> u32 { 8 / n }
fn increment(_ n: u32) -> u32 { n + 1 }

pub fn main() uses (
    at: Invocation,
    src: ReadBuffer<0, u32>,
    dst: mut WriteBuffer<1, u32>,
) {
    if at.global_x() == 0 {
        let x = src.load(0)
        let bump = |v: u32| v + 1
        var offset = x
        let shift = |v: u32| offset + v
        offset = x + 9
        let adjusted = apply_mut(|v: own u32| v + x, shift(offset))
        dst.store(0, bump(x) + adjusted)
        dst.store(1, with_capture(x, 2, 3) * 100 + with_capture(x + 2, 5, 3))

        var state: u32 = 0
        let combine = |a: u32, b: u32| a * 100 + b
        dst.store(2, combine(append(mut state, 1), append(mut state, 2)))
        dst.store(3, state)

        dst.store(4, scale<u32>(x + 1, 5))
        dst.store(5, if scale<i32>(-3, 5) == -15 { 1 } else { 0 })
        dst.store(6, apply_owned(square<u32>, x + 3))

        let empty = |v: u32| v + 1
        let mixed = |v: u32| empty(v) * x
        let nested = |v: u32| {
            let inner = |w: u32| w + v + x
            inner(1)
        }
        dst.store(7, mixed(3))
        dst.store(8, nested(3))

        let b = x == 2
        let s: u8 = 255
        let p = Point { x: 1, y: 2 }
        let fields = |v: u32| if b { v + s as u32 + p.y } else { p.x }
        let signed: i32 = -3
        let multiply = |v: i32| v * signed
        dst.store(9, fields(1))
        dst.store(10, if multiply(4) == -12 { 1 } else { 0 })

        let write = |v: u32| {
            dst.store(11, v)
            dst.store(12, v)
            if v == 1 {
                dst.store(13, 10)
            }
            v
        }
        let first = apply(write, 1)
        let second = apply(write, 2)
        dst.store(12, first * 10 + second)

        let denominator = src.load(1)
        let n = src.load(2)
        dst.store(14, combine(divide(denominator), increment(n)))
        let ratio = |v: u32| v / denominator
        dst.store(15, ratio(n))
        let final_divisor = src.load(3)
        let checked = |v: u32| v / final_divisor
        dst.store(16, forward(checked, n))
        let inverse = |v: u32| 8 / v
        dst.store(17, inverse(increment(src.load(4))))
    }
}

pub fn unsupported_body(_ seed: u32) -> bool {
    let f = |v: u32| (v as u256) * (seed as u256) == 1
    f(seed)
}

pub fn recursive(_ n: u32) -> u32 {
    let recurse = |v: u32| recursive(v)
    recurse(n)
}

pub fn product(_ n: u32) -> u32 {
    let combine = |(a, b): (own u32, ref u32)| a + b
    combine((1, ref n))
}
"#;

fn assert_refusal<'db>(
    db: &'db driver::DriverDataBase,
    top_mod: hir::hir_def::TopLevelMod<'db>,
    function: &str,
    expected: &[&str],
) {
    let func = find_func(db, top_mod, function).unwrap();
    let why = lower_function(db, func).err().expect("expected refusal");
    for text in expected {
        assert!(why.message.contains(text), "expected {text:?} in {why}");
    }
    println!("{why}");
}

#[test]
fn closure() {
    with_source("closure.fe", SOURCE, Target::Gpu, |db, top_mod| {
        let position = |literal: &str, column: usize| {
            let line = SOURCE
                .lines()
                .position(|line| line.contains(literal))
                .unwrap()
                + 1;
            format!("closure.fe:{line}:{column}`")
        };
        assert_refusal(
            db,
            top_mod,
            "unsupported_body",
            &[
                "in callee `unsupported_body::closure at ",
                &position("let f = |v", 13),
                "u256",
            ],
        );
        assert_refusal(
            db,
            top_mod,
            "recursive",
            &["recursive::closure at ", "cycle (recursion)"],
        );
        assert_refusal(
            db,
            top_mod,
            "product",
            &[
                "product::closure at ",
                "closure parameter 1 is a product of accesses",
            ],
        );

        let main = find_func(db, top_mod, "main").unwrap();
        let lowered = lower_function(db, main).unwrap_or_else(|why| panic!("{why}"));
        assert!(lowered.manifest.as_ref().unwrap().status);
        let (wgsl, _) = wgsl_roundtrip(&lowered.module);

        const SENTINEL: u32 = 0xDEAD_BEEF;
        let prefix = [18, 817, 112, 12, 15, 1, 25, 8, 6, 258, 1, 2, 12, 10];
        for (input, fault, tail) in [
            ([2, 2, 6, 3, 3], None, [407, 3, 2, 2]),
            (
                [2, 0, u32::MAX, 3, 3],
                Some(FaultKind::DivisionByZero),
                [SENTINEL; 4],
            ),
            (
                [2, 2, u32::MAX, 3, 3],
                Some(FaultKind::Overflow),
                [SENTINEL; 4],
            ),
            (
                [2, 2, 6, 0, 3],
                Some(FaultKind::DivisionByZero),
                [407, 3, SENTINEL, SENTINEL],
            ),
            (
                [2, 2, 6, 3, u32::MAX],
                Some(FaultKind::Overflow),
                [407, 3, 2, SENTINEL],
            ),
        ] {
            let want: Vec<_> = prefix.into_iter().chain(tail).chain([SENTINEL]).collect();
            let buffers = BTreeMap::from([(0, input.to_vec()), (1, vec![SENTINEL; want.len()])]);
            let mut state = StageState {
                buffers: buffers.clone(),
                global_x: 0,
            };
            let outcome = run_dispatch(&lowered.module, lowered.root, &mut state, 64).unwrap();
            let expected = fault.map_or(Dispatch::Completed, |kind| Dispatch::Faulted {
                code: kind.code(),
                invocation: 0,
            });
            assert_eq!(outcome, expected, "{input:?}");
            assert_eq!(state.buffers[&1], want, "{input:?}");

            let gpu = device::run_stage(&wgsl, &buffers, 1, 1, true);
            assert!(
                gpu.adapter.to_ascii_lowercase().contains("llvmpipe"),
                "expected llvmpipe, got {}",
                gpu.adapter
            );
            assert_eq!(
                gpu.status,
                Some(fault.map_or(0, FaultKind::code)),
                "{input:?}"
            );
            assert_eq!(gpu.output, want, "{input:?}");
            println!("closure {input:?}: interpreter and {} match", gpu.adapter);
        }
    });
}
