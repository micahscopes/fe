mod common;

use ::common::compilation::Target;
use common::{device, find_func, wgsl_roundtrip, with_source};
use fe_gpu::gir::FaultKind;
use fe_gpu::interp::{Dispatch, StageState, run_dispatch};
use fe_gpu::lower::lower_function;
use std::collections::BTreeMap;

const SOURCE: &str = r#"
use core::ops::Drop
use std::gpu::{Invocation, ReadBuffer, WriteBuffer}

fn count<const N: usize>(_ seed: u32) -> u32 {
    var total = seed
    for i in 0..N {
        total = total * 10 + if i == 0 { 0 } else { 1 }
    }
    total
}

fn runtime_count(_ seed: u32, _ end: usize) -> u32 {
    var total = seed
    for i in 0..end {
        total = total * 10 + if i == 0 { 0 } else { 1 }
    }
    total
}

fn pack<T>(_ item: own T, _ tail: u32) -> ((), T, u32) {
    ((), item, tail)
}

fn mark(_ state: mut u32, _ divisor: u32) {
    state = 12 / divisor
}

fn increment(_ n: u32) -> u32 { n + 1 }

pub fn main() uses (
    at: Invocation,
    src: ReadBuffer<0, u32>,
    dst: mut WriteBuffer<1, u32>,
) {
    if at.global_x() == 0 {
        let end = src.load(0) as usize
        let index = src.load(1) as usize
        let divisor = src.load(2)
        let n = src.load(3)
        var literal = n
        for i in 0..2 {
            literal = literal * 10 + if i == 0 { 0 } else { 1 }
        }
        dst.store(0, literal)
        dst.store(1, count<2>(n))
        dst.store(2, count<0>(n))
        dst.store(3, runtime_count(n, end))

        let three: u32 = 3
        var packed = pack((n, (), three), 8)
        packed.1.2 = packed.1.2 + 1
        dst.store(4, packed.1.0 * 100 + packed.1.2 * 10 + packed.2)

        var state: u32 = 0
        let observed = (mark(mut state, divisor), state, increment(n))
        dst.store(5, observed.1 * 10 + observed.2)

        let erased: [(); 2] = [(), ()]
        let _ignored = erased[index]
        dst.store(6, 99)
    }
}

pub fn unsupported_field(_ mixed: ((), u256, u32)) -> u32 {
    mixed.2
}

struct Token {}

impl Drop for Token {
    fn drop(own self) {
        assert!(false)
    }
}

pub fn drop_field(_ n: u32) -> u32 {
    let mixed = (Token {}, n)
    mixed.1
}
"#;

#[test]
fn aggregate() {
    with_source("aggregate.fe", SOURCE, Target::Gpu, |db, top| {
        let lower = |name| lower_function(db, find_func(db, top, name).expect("function"));
        let stage = lower("main").unwrap_or_else(|diag| panic!("{diag}"));
        assert!(stage.manifest.as_ref().expect("stage manifest").status);
        let (wgsl, _) = wgsl_roundtrip(&stage.module);
        for line in wgsl
            .lines()
            .filter(|line| line.contains("Range") && line.contains('('))
        {
            println!("range WGSL: {}", line.trim());
        }

        const SENTINEL: u32 = 0xDEAD_BEEF;
        for (input, fault, want) in [
            (
                [3, 1, 3, 5],
                None,
                [501, 501, 5, 5011, 548, 46, 99, SENTINEL],
            ),
            ([0, 0, 2, 2], None, [201, 201, 2, 2, 248, 63, 99, SENTINEL]),
            (
                [2, 0, 0, 5],
                Some(FaultKind::DivisionByZero),
                [501, 501, 5, 501, 548, SENTINEL, SENTINEL, SENTINEL],
            ),
            (
                [1, 2, 3, 5],
                Some(FaultKind::IndexOutOfBounds),
                [501, 501, 5, 50, 548, 46, SENTINEL, SENTINEL],
            ),
        ] {
            let buffers = BTreeMap::from([(0, input.to_vec()), (1, vec![SENTINEL; want.len()])]);
            let mut state = StageState {
                buffers: buffers.clone(),
                global_x: 0,
            };
            let dispatch = run_dispatch(&stage.module, stage.root, &mut state, 64)
                .expect("interpreter dispatch");
            let expected = fault.map_or(Dispatch::Completed, |kind| Dispatch::Faulted {
                code: kind.code(),
                invocation: 0,
            });
            assert_eq!(dispatch, expected, "{input:?}: interpreter status");
            assert_eq!(state.buffers[&1], want, "{input:?}: interpreter output");

            let gpu = device::run_stage(&wgsl, &buffers, 1, 1, true);
            assert!(
                gpu.adapter.to_ascii_lowercase().contains("llvmpipe"),
                "expected llvmpipe, got {}",
                gpu.adapter
            );
            let status = fault.map_or(0, FaultKind::code);
            assert_eq!(gpu.status, Some(status), "{input:?}: Vulkan status");
            assert_eq!(gpu.output, want, "{input:?}: Vulkan output");
            println!(
                "{input:?}: interpreter and {} matched {want:?}, status {status}",
                gpu.adapter
            );
        }

        for (name, expected) in [
            ("unsupported_field", "u256"),
            (
                "drop_field",
                "erased product field 0 has unsupported drop glue",
            ),
        ] {
            let Err(diag) = lower(name) else {
                panic!("{name} lowered unexpectedly");
            };
            assert!(diag.message.contains(expected), "{diag}");
            println!("{name}: {diag}");
        }
    });
}
