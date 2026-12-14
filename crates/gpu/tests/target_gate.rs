//! The GPU compilation target reaches the front end: its root provider and its `usize` come
//! from the target. Each program is checked with the front end's diagnostics only, without
//! lowering, except `refuses_non_gpu_target`.

mod common;

use ::common::compilation::Target;
use common::diagnostics_for;
use common::find_func;
use fe_gpu::lower::lower_function;

/// `b` needs the EVM storage capability, and `a` and the entry `main` pass the need on in
/// their `uses` clauses, so the only thing missing on a target is a root effect that provides it.
const STORAGE_TWO_CALLS_DEEP: &str = r#"
use std::evm::{RawStorage, read_storage_word}

fn b() -> u256 uses (storage: RawStorage) {
    read_storage_word(0)
}

fn a() -> u256 uses (storage: RawStorage) {
    b()
}

pub fn main() -> u256 uses (storage: RawStorage) {
    a()
}
"#;

#[test]
fn storage_two_calls_deep_is_refused() {
    let diags = diagnostics_for("gate_storage.fe", STORAGE_TWO_CALLS_DEEP, Target::Gpu);
    println!("GATE_STORAGE_GPU\n{diags}");
    assert!(!diags.is_empty(), "the gpu root must not supply RawStorage");
    assert!(
        diags.contains("the root effect `Host` does not provide `RawStorage`"),
        "{diags}"
    );
}

#[test]
fn storage_two_calls_deep_is_accepted_on_evm() {
    let diags = diagnostics_for("gate_storage.fe", STORAGE_TWO_CALLS_DEEP, Target::Evm);
    println!("GATE_STORAGE_EVM\n{diags}");
    assert!(diags.is_empty(), "{diags}");
}

const USIZE_2_POW_32: &str = r#"
pub fn too_big() -> usize {
    4294967296
}
"#;

#[test]
fn usize_is_32_bits() {
    let gpu = diagnostics_for("gate_usize.fe", USIZE_2_POW_32, Target::Gpu);
    println!("GATE_USIZE_GPU\n{gpu}");
    assert!(!gpu.is_empty(), "2^32 must not fit a 32-bit `usize`");
    let native = diagnostics_for("gate_usize.fe", USIZE_2_POW_32, Target::Native);
    println!("GATE_USIZE_NATIVE\n{native}");
    assert!(native.is_empty(), "{native}");
}

#[test]
fn refuses_non_gpu_target() {
    common::with_fixture_for("orbit_step.fe", Target::Evm, |db, top_mod| {
        let f = find_func(db, top_mod, "exceeds_four").expect("exceeds_four");
        let err = match lower_function(db, f) {
            Ok(_) => panic!("an Evm database must not lower for the gpu"),
            Err(err) => err,
        };
        println!("GATE_REFUSES\n{err}");
        assert!(err.message.contains("`usize` is 256 bits"), "{err}");
        assert!(err.message.contains("`evm`"), "{err}");
    });
}
