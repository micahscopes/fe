mod common;

use ::common::compilation::Target;
use common::{device, find_func, wgsl_roundtrip, with_source};
use fe_gpu::gir::FaultKind;
use fe_gpu::interp::{Dispatch, StageState, run_dispatch};
use fe_gpu::lower::{Lowered, lower_function};
use std::collections::BTreeMap;

const SOURCE: &str = r#"
use core::Option
use std::gpu::{Invocation, ReadBuffer, WriteBuffer}

struct Pair {
    left: u32,
    right: u32,
}

impl Copy for Pair {}

fn choose<const N: usize>(_ values: own [Pair; N], _ at: usize, _ indexed: bool) -> ref Pair {
    if indexed {
        return ref values[at]
    }
    ref values[0]
}

impl Pair {
    fn at(self: Self, _ second: bool) -> ref u32 {
        if second { ref self.right } else { ref self.left }
    }
}

fn borrowed(_ values: [Pair; 2], _ index: usize) -> ref Pair {
    ref values[index]
}

fn forwarded(_ values: [Pair; 2], _ index: usize, _ second: bool) -> ref u32 {
    ref borrowed(values, index).at(second)
}

fn forwarded_field(_ values: [Pair; 2], _ index: usize) -> ref u32 {
    ref borrowed(values, index).left
}

struct Snapshot { word: u32 }

fn snapshot(_ value: ref Snapshot) -> ref Snapshot {
    ref value
}

fn sum_ref(_ a: u32, _ b: u32) -> ref u32 {
    a + b
}

fn peek(_ value: ref u32) -> u32 {
    value + 1
}

fn peek_temp(_ value: u32) -> u32 {
    peek(ref value)
}

fn gather<const N: usize>(_ values: own [u32; N], _ index: usize) -> u32 {
    let read = |i: own usize| values[i]
    read(index)
}

fn mutable(_ values: mut [u32; 2]) -> mut u32 {
    mut values[1]
}

pub fn mutable_refusal() -> u32 {
    var values: [u32; 2] = [8, 9]
    mutable(mut values) = 15
    values[1]
}

fn with_slide(_ value: u32, _ state: mut [u32; 2]) -> ref u32 {
    yield ref value
    state[0] = 99
}

pub fn slide_refusal(_ value: u32) -> u32 {
    var state: [u32; 2] = [0, 0]
    let result: u32 = with_slide(value, mut state)
    result + state[0]
}

fn forward_slide(_ value: u32, _ state: mut [u32; 2]) -> ref u32 {
    ref with_slide(value, mut state)
}

pub fn forwarded_slide_refusal(_ value: u32) -> u32 {
    var state: [u32; 2] = [0, 0]
    forward_slide(value, mut state)
}

fn maybe(_ value: ref u32, _ some: bool) -> Option<ref u32> {
    if some { Option::Some(ref value) } else { Option::None }
}

pub fn sum_shape_refusal(_ value: u32, _ some: bool) -> u32 {
    if let Option::Some(grant) = maybe(ref value, some) { grant } else { 0 }
}

pub fn main() uses (
    invocation: Invocation,
    input: ReadBuffer<0, u32>,
    output: mut WriteBuffer<1, u32>,
) {
    if invocation.global_x() == 0 {
        let index = input.load(0) as usize
        let weights: [u32; 6] = [0, 0, 0, 7, 2, 8]
        var digits: u32 = 1
        for digit in 3..6 {
            digits = digits * 10 + weights[digit]
        }
        for digit in 5..5 {
            digits = weights[digit]
        }
        output.store(0, digits)

        let a = Pair { left: 11, right: 13 }
        let b = Pair { left: 19, right: 23 }
        let c = Pair { left: 29, right: 31 }
        let short: [Pair; 2] = [a, b]
        let long: [Pair; 3] = [b, a, c]
        let first = ref choose(long, index, false)
        output.store(1, first.left * 10 + first.right)

        if index < 2 {
            let second = ref choose(short, index, true)
            output.store(2, second.left * 10 + second.right)
            let left = ref forwarded_field(short, index)
            let right = ref borrowed(short, (index + 1) % 2)
            output.store(3, left * 100 + right.right)
            let pick = |i: usize| choose(short, i, true).left
            let other = |i: usize| (i + 1) % 2
            output.store(4, pick(index) + forwarded(short, other(index), true))
            let record = Snapshot { word: 40 }
            let grant = ref snapshot(ref record)
            output.store(5, sum_ref(grant.word, peek_temp(1)))
            output.store(6, gather([71, 73], index))
        } else if index == 2 {
            let _unused = ref choose(short, index, true)
            output.store(2, 99)
        } else {
            let divisor = input.load(1)
            let _unused = ref forwarded(short, ((8 / divisor) + 2) as usize, false)
            output.store(2, 99)
        }
    }
}

pub fn runtime_range() uses (
    invocation: Invocation,
    input: ReadBuffer<0, u32>,
    output: mut WriteBuffer<1, u32>,
) {
    if invocation.global_x() == 0 {
        let lo = input.load(0) as usize
        let hi = input.load(1) as usize
        let a = Pair { left: 11, right: 13 }
        let b = Pair { left: 19, right: 23 }
        let short: [Pair; 2] = [a, b]
        var acc: u32 = 1
        for index in lo..hi {
            acc = acc * 10 + forwarded(short, index, false)
            if index == 0 { output.store(0, acc) } else { output.store(1, acc) }
        }
        output.store(2, acc)
    }
}
"#;

type DispatchCase<'a, const N: usize> = (&'a str, [u32; 2], Option<FaultKind>, [u32; N]);

fn check_dispatches<const N: usize>(stage: &Lowered, cases: &[DispatchCase<'_, N>]) {
    let (wgsl, _) = wgsl_roundtrip(&stage.module);
    assert!(stage.manifest.as_ref().expect("stage manifest").status);
    for &(name, input, fault, want) in cases {
        let buffers = BTreeMap::from([(0, input.to_vec()), (1, vec![SENTINEL; N])]);
        let mut state = StageState {
            buffers: buffers.clone(),
            global_x: 0,
        };
        let dispatch =
            run_dispatch(&stage.module, stage.root, &mut state, 64).expect("interpreter dispatch");
        let status = fault.map_or(0, FaultKind::code);
        let expected = if fault.is_some() {
            Dispatch::Faulted {
                code: status,
                invocation: 0,
            }
        } else {
            Dispatch::Completed
        };
        assert_eq!(dispatch, expected, "{name}: interpreter status");
        assert_eq!(state.buffers[&1], want, "{name}: interpreter output");

        let gpu = device::run_stage(&wgsl, &buffers, 1, 1, true);
        assert!(
            gpu.adapter.to_ascii_lowercase().contains("llvmpipe"),
            "expected llvmpipe, got {}",
            gpu.adapter
        );
        assert_eq!(gpu.status, Some(status), "{name}: Vulkan status");
        assert_eq!(gpu.output, want, "{name}: Vulkan output");
        println!(
            "{name}: interpreter and {} matched {want:?}, status {status}",
            gpu.adapter
        );
    }
}

const SENTINEL: u32 = 0xDEAD_BEEF;

#[test]
fn projection() {
    use FaultKind::{DivisionByZero, IndexOutOfBounds};

    with_source("projection.fe", SOURCE, Target::Gpu, |db, top| {
        let lower = |name| lower_function(db, find_func(db, top, name).expect("function"));
        let before_fault = [1728, 213, SENTINEL, SENTINEL, SENTINEL, SENTINEL, SENTINEL];
        check_dispatches(
            &lower("main").unwrap_or_else(|diag| panic!("{diag}")),
            &[
                ("index 0", [0, 0], None, [1728, 213, 123, 1123, 34, 42, 71]),
                ("index 1", [1, 0], None, [1728, 213, 213, 1913, 32, 42, 73]),
                ("unused grant", [2, 0], Some(IndexOutOfBounds), before_fault),
                ("argument fault", [3, 0], Some(DivisionByZero), before_fault),
                (
                    "forwarded ramp fault",
                    [3, 8],
                    Some(IndexOutOfBounds),
                    before_fault,
                ),
            ],
        );
        check_dispatches(
            &lower("runtime_range").unwrap_or_else(|diag| panic!("{diag}")),
            &[
                ("runtime range", [0, 2], None, [21, 229, 229]),
                (
                    "runtime range fault",
                    [0, 3],
                    Some(IndexOutOfBounds),
                    [21, 229, SENTINEL],
                ),
            ],
        );

        for (name, callee, expected) in [
            (
                "mutable_refusal",
                "mutable",
                "only a single read-only projection",
            ),
            (
                "slide_refusal",
                "with_slide",
                "projection with an executable slide",
            ),
            (
                "forwarded_slide_refusal",
                "with_slide",
                "projection with an executable slide",
            ),
            (
                "sum_shape_refusal",
                "maybe",
                "only a single read-only projection",
            ),
        ] {
            let Err(diag) = lower(name) else {
                panic!("{name} lowered unexpectedly");
            };
            assert_eq!(diag.function, name);
            assert!(
                diag.message.contains(&format!("in callee `{callee}`")),
                "{diag}"
            );
            assert!(diag.message.contains(expected), "{name}: {diag}");
            println!("{name}: {diag}");
        }
        let Err(diag) = lower("borrowed") else {
            panic!("projection root lowered unexpectedly");
        };
        assert_eq!(diag.function, "borrowed");
        assert!(
            diag.message
                .contains("a projection can only be lowered as a callee"),
            "{diag}"
        );
        println!("projection root: {diag}");
    });

    let conflicting_write = format!(
        "{SOURCE}{}",
        r#"
pub fn reservation_conflict(_ pair: Pair) -> u32 {
    var values: [Pair; 2] = [pair, pair]
    let grant = ref forwarded(values, 0, false)
    values[0].left = 5
    grant + 1
}

fn reserved_field(_ values: ref [Pair; 2]) -> ref u32 {
    ref values[0].left
}

fn forward_reserved(_ values: ref [Pair; 2]) -> ref u32 {
    ref reserved_field(ref values)
}

pub fn explicit_reservation_conflict(_ pair: Pair) -> u32 {
    var values: [Pair; 2] = [pair, pair]
    let grant = ref forward_reserved(ref values)
    values[0].left = 5
    grant + 1
}
"#
    );
    with_source(
        "projection_reservation.fe",
        &conflicting_write,
        Target::Gpu,
        |db, top| {
            for name in ["reservation_conflict", "explicit_reservation_conflict"] {
                let func = find_func(db, top, name).expect("function");
                let Err(diag) = lower_function(db, func) else {
                    panic!("{name} lowered with a conflicting write");
                };
                assert_eq!(diag.function, name);
                assert!(
                    diag.message
                        .contains("semantic access checking failed: access conflict"),
                    "{diag}"
                );
                println!("{name}: {diag}");
            }
        },
    );
}

#[test]
fn constant_schedule_projection() {
    let source = r#"
struct Plan { layers: [u32; 2], work: u64 }
const PICK: Plan = Plan { layers: [3, 7], work: 4294967296 }
const LAYERS: [u32; 2] = PICK.layers
pub fn projected(_ i: usize) -> u32 { PICK.layers[i] }
pub fn staged(_ i: usize) -> u32 { LAYERS[i] }
pub fn score() -> u64 { PICK.work }
"#;
    with_source("schedule_projection.fe", source, Target::Gpu, |db, top| {
        let score = find_func(db, top, "score").unwrap();
        let err = lower_function(db, score)
            .err()
            .expect("runtime u64 remains unsupported");
        assert!(err.message.contains("u64"), "{err}");
        for name in ["staged", "projected"] {
            let f = find_func(db, top, name).unwrap();
            let entry = lower_function(db, f).unwrap_or_else(|e| panic!("{name}: {e}"));
            use fe_gpu::gir::Val;
            use fe_gpu::interp::{EvalError, run};
            for (i, expected) in [(0, 3), (1, 7)] {
                let out = run(&entry.module, entry.root, vec![Val::U32(i)]).unwrap();
                assert_eq!(out.ret, Some(Val::U32(expected)));
            }
            let err = run(&entry.module, entry.root, vec![Val::U32(2)]).unwrap_err();
            assert_eq!(err, EvalError::Fault(FaultKind::IndexOutOfBounds.code()));
            wgsl_roundtrip(&entry.module);
        }
    });
}
