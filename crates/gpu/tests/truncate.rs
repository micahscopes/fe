mod common;

use common::{device, find_func, wgsl_roundtrip, with_fixture};
use fe_gpu::gir::Val;
use fe_gpu::interp::{Dispatch, StageState, run, run_dispatch};
use fe_gpu::lower::{Options, lower_function_with};
use std::collections::BTreeMap;

#[test]
fn primitive_truncation() {
    with_fixture("truncate.fe", |db, top| {
        let mut values = vec![0, 1, 255, 256, 65535, 65536, 0x8000_0000, u32::MAX];
        let mut rng = common::rng::Rng(37);
        values.extend((0..95).map(|_| rng.next_u32()));
        let mut expected = Vec::new();
        for &v in &values {
            expected.extend([v, v, v & 255, v & 65535]);
        }
        expected.resize(512, 0xdead_beef);
        for enabled in [false, true] {
            let options = Options {
                forward_temps: enabled,
                simplify: enabled,
            };
            let lower = |name| {
                lower_function_with(db, find_func(db, top, name).unwrap(), options)
                    .unwrap_or_else(|e| panic!("{e}"))
            };
            let offset = lower("offset");
            for &v in &values {
                let result = run(&offset.module, offset.root, vec![Val::U32(v)]).unwrap();
                assert_eq!(result.ret, Some(Val::U32(v)));
            }
            let kernel = lower("narrow");
            let (wgsl, _) = wgsl_roundtrip(&kernel.module);
            let mut state = StageState {
                buffers: BTreeMap::from([(0, values.clone()), (1, vec![0xdead_beef; 512])]),
                global_x: 0,
            };
            let gpu =
                device::run_stage(&wgsl, &state.buffers, 1, 2, kernel.manifest.unwrap().status);
            assert_eq!(gpu.status, Some(0));
            assert_eq!(gpu.output, expected);
            assert_eq!(
                run_dispatch(&kernel.module, kernel.root, &mut state, 128).unwrap(),
                Dispatch::Completed
            );
            assert_eq!(state.buffers[&1], expected);
            let bad = lower("from_load");
            let mut state = StageState {
                buffers: BTreeMap::from([(0, vec![1]), (1, vec![0xdead_beef])]),
                global_x: 0,
            };
            let (text, _) = wgsl_roundtrip(&bad.module);
            let fault =
                device::run_stage(&text, &state.buffers, 1, 1, bad.manifest.unwrap().status);
            assert_ne!(fault.status.unwrap(), 0);
            assert_eq!(fault.output, [0xdead_beef]);
            assert!(matches!(
                run_dispatch(&bad.module, bad.root, &mut state, 1).unwrap(),
                Dispatch::Faulted { .. }
            ));
            assert_eq!(state.buffers[&1], [0xdead_beef]);
        }
    });
}

#[test]
fn user_truncation_is_an_ordinary_call() {
    common::with_source(
        "namesake.fe",
        r#"
trait IntDowncast {
    const fn downcast_truncate(self) -> u32
}
impl IntDowncast for u32 {
    const fn downcast_truncate(self) -> u32 { self ^ 37 }
}
pub fn custom(_ x: u32) -> u32 { IntDowncast::downcast_truncate(x) }
"#,
        ::common::compilation::Target::Gpu,
        |db, top| {
            let kernel =
                fe_gpu::lower::lower_function(db, find_func(db, top, "custom").unwrap()).unwrap();
            let result = run(&kernel.module, kernel.root, vec![Val::U32(255)]).unwrap();
            assert_eq!(result.ret, Some(Val::U32(255 ^ 37)));
        },
    );
}

// The core blanket implementation also accepts custom IntWord values.
// A user-defined conversion may observe more than the low source bits.
#[test]
fn custom_word_is_not_a_primitive_cast() {
    common::with_source(
        "custom_word.fe",
        r#"
use core::num::{IntDowncast, IntWord}
struct Word { x: u32 }
impl core::Copy for Word {}
impl IntWord for Word {
    const MASK: u256 = 0xffffffff
    const SIGN_BIT: u256 = 0
    const IS_SIGNED: bool = false
    const fn to_word(self) -> u256 { (self.x ^ 37) as u256 }
    const fn from_word(_ x: u256) -> Self { Word { x: 42 } }
}
pub fn custom(_ x: u32) -> u32 {
    let w = Word { x }
    w.downcast_truncate()
}
"#,
        ::common::compilation::Target::Gpu,
        |db, top| {
            let f = find_func(db, top, "custom").unwrap();
            match fe_gpu::lower::lower_function(db, f) {
                Ok(kernel) => {
                    let result = run(&kernel.module, kernel.root, vec![Val::U32(255)]).unwrap();
                    assert_eq!(result.ret, Some(Val::U32(255 ^ 37)));
                }
                Err(e) => assert!(e.message.contains("u256"), "{e}"),
            }
        },
    );
}
