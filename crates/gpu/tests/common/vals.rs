//! Helpers to build and read interpreter values for the kernels.

use fe_gpu::gir::Val;

pub fn word(v: &Val) -> u32 {
    match v {
        Val::U32(x) => *x,
        Val::I32(x) => *x as u32,
        Val::Bool(b) => *b as u32,
        other => panic!("expected a word, got {other:?}"),
    }
}

pub fn words(v: &Val) -> Vec<u32> {
    let mut out = Vec::new();
    v.words(&mut out);
    out
}

/// A struct { sign: u32, digits: [u32; N] }.
pub fn fixed_val(sign: u32, digits: &[u32]) -> Val {
    Val::Struct(vec![
        Val::U32(sign),
        Val::Array(digits.iter().map(|d| Val::U32(*d)).collect()),
    ])
}
