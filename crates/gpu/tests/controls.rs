mod common;

use ::common::compilation::Target;
use common::{device, find_func, wgsl_roundtrip, with_source};
use fe_gpu::interp::{Dispatch, StageState, run_dispatch};
use fe_gpu::lower::lower_function;
use std::collections::BTreeMap;

const STAGE_SOURCE: &str = r#"
use std::gpu::{Invocation, ReadBuffer, WriteBuffer}

struct Pair { left: u32, right: u32 }

impl Copy for Pair {}

impl Pair {
    fn at(self: Self, _ second: bool) -> ref u32 {
        if second { ref self.right } else { ref self.left }
    }
}

fn borrowed(_ values: [Pair; 2], _ index: usize) -> ref Pair {
    ref values[index]
}

fn forwarded(_ values: [Pair; 2], _ index: usize) -> ref u32 {
    ref borrowed(values, index).at(true)
}

fn deep(_ values: [Pair; 2], _ index: usize) -> ref u32 {
    ref forwarded(values, index)
}

fn apply_owned<K, F: Fn(own K) -> K>(_ f: F, _ x: own K) -> K uses F::E {
    f(x)
}

pub fn main() uses (
    at: Invocation,
    src: ReadBuffer<0, u32>,
    dst: mut WriteBuffer<1, u32>,
) {
    if at.global_x() == 0 {
        let unit_id = |u: own ()| u
        let _unit: () = apply_owned(unit_id, ())
        dst.store(0, 7)

        let values: [Pair; 2] = [Pair { left: 11, right: 13 }, Pair { left: 19, right: 23 }]
        let word: u32 = deep(values, src.load(0) as usize)
        dst.store(1, word)
        dst.store(2, 91)
    }
}
"#;

const CAPTURE_SOURCE: &str = r#"
use core::ops::Drop

struct Token {}

impl Drop for Token {
    fn drop(own self) { assert!(false) }
}

pub fn captured_token(_ n: u32) -> u32 {
    let t = Token {}
    let f = |v: u32| {
        let _r = ref t
        v + n
    }
    f(1)
}
"#;

#[test]
fn controls() {
    with_source("controls.fe", STAGE_SOURCE, Target::Gpu, |db, top| {
        let main = find_func(db, top, "main").expect("stage function");
        let stage = lower_function(db, main).unwrap_or_else(|diag| panic!("{diag}"));
        assert!(stage.manifest.as_ref().expect("stage manifest").status);
        let (wgsl, _) = wgsl_roundtrip(&stage.module);

        const SENTINEL: u32 = 0xDEAD_BEEF;
        for (index, dispatch, status, want) in [
            (0, Dispatch::Completed, 0, [7, 13, 91, SENTINEL]),
            (
                2,
                Dispatch::Faulted {
                    code: 50,
                    invocation: 0,
                },
                50,
                [7, SENTINEL, SENTINEL, SENTINEL],
            ),
        ] {
            let buffers = BTreeMap::from([(0, vec![index]), (1, vec![SENTINEL; want.len()])]);
            let mut state = StageState {
                buffers: buffers.clone(),
                global_x: 0,
            };
            let outcome = run_dispatch(&stage.module, stage.root, &mut state, 64)
                .expect("interpreter dispatch");
            assert_eq!(outcome, dispatch, "index {index}: interpreter status");
            assert_eq!(state.buffers[&1], want, "index {index}: interpreter output");

            let gpu = device::run_stage(&wgsl, &buffers, 1, 1, true);
            assert!(
                gpu.adapter.to_ascii_lowercase().contains("llvmpipe"),
                "expected llvmpipe, got {}",
                gpu.adapter
            );
            assert_eq!(gpu.status, Some(status), "index {index}: Vulkan status");
            assert_eq!(gpu.output, want, "index {index}: Vulkan output");
            println!(
                "index {index}: interpreter and {} matched {want:?}, status {status}",
                gpu.adapter
            );
        }
    });

    with_source(
        "controls_capture.fe",
        CAPTURE_SOURCE,
        Target::Gpu,
        |db, top| {
            let func = find_func(db, top, "captured_token").expect("capture function");
            let Err(diag) = lower_function(db, func) else {
                panic!("captured_token lowered with a destructor-bearing capture");
            };
            let line = CAPTURE_SOURCE
                .lines()
                .position(|line| line.contains("let f = |v:"))
                .expect("closure source line")
                + 1;
            let location = format!("captured_token::closure at controls_capture.fe:{line}:13");
            println!("{diag}");
            for expected in [location.as_str(), "capture `t` (index 0)", "drop glue"] {
                assert!(
                    diag.message.contains(expected),
                    "expected {expected:?} in {diag}"
                );
            }
        },
    );
}
