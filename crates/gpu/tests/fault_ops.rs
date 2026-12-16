//! The tests of overflow, division and shift in the lowering, run in the GIR interpreter against
//! Rust's own operations: `checked_*` decides whether the operation faults, and with which
//! code. Each operation is a scalar function of `fixtures/fault_ops.fe`, lowered once, validated
//! with Naga, and run on boundary values and pseudo-random pairs. The line printed per operation is
//! `FAULTOPS <name> cases=<n> faults=<n> mismatches=<n>`.

mod common;

use common::rng::Rng;
use common::{find_func, wgsl_roundtrip, with_fixture};
use fe_gpu::gir::{FaultKind, Val};
use fe_gpu::interp::{EvalError, run};
use fe_gpu::lower::lower_function;

type Expect = Result<Val, FaultKind>;

fn u(x: u32) -> Val {
    Val::U32(x)
}

fn i(x: i32) -> Val {
    Val::I32(x)
}

fn overflow<T>(v: Option<T>, f: impl Fn(T) -> Val) -> Expect {
    v.map(f).ok_or(FaultKind::Overflow)
}

/// Lower the function `name`, check that the module validates, and run it on every case.
fn check(name: &str, cases: Vec<(Vec<Val>, Expect)>) -> usize {
    with_fixture("fault_ops.fe", |db, top_mod| {
        let f = find_func(db, top_mod, name).unwrap_or_else(|| panic!("no function {name}"));
        let lowered = lower_function(db, f).unwrap_or_else(|e| panic!("{name}: {e}"));
        wgsl_roundtrip(&lowered.module);
        let mut faults = 0;
        let mut mismatches = 0;
        for (args, want) in &cases {
            let got = match run(&lowered.module, lowered.root, args.clone()) {
                Ok(out) => Ok(out.ret.expect("a result")),
                Err(EvalError::Fault(code)) => Err(FaultKind::from_code(code)
                    .unwrap_or_else(|| panic!("{name}: unknown fault code {code:#x}"))),
                Err(e) => panic!("{name}{args:?}: the interpreter failed with {e}"),
            };
            faults += got.is_err() as usize;
            if &got != want {
                mismatches += 1;
                if mismatches <= 5 {
                    println!("MISMATCH {name}{args:?} got={got:?} want={want:?}");
                }
            }
        }
        println!(
            "FAULTOPS {name} cases={} faults={faults} mismatches={mismatches}",
            cases.len()
        );
        assert_eq!(mismatches, 0, "{name}");
        assert!(faults < cases.len(), "{name}: every case faults");
        faults
    })
}

const U32_EDGES: &[u32] = &[
    0,
    1,
    2,
    3,
    5,
    255,
    256,
    257,
    46340,
    46341,
    65534,
    65535,
    65536,
    65537,
    0x7fff_ffff,
    0x8000_0000,
    0x8000_0001,
    0xffff_fffe,
    0xffff_ffff,
];

const I32_EDGES: &[i32] = &[
    i32::MIN,
    i32::MIN + 1,
    -65537,
    -65536,
    -46341,
    -46340,
    -256,
    -3,
    -2,
    -1,
    0,
    1,
    2,
    3,
    255,
    46340,
    46341,
    65535,
    65536,
    65537,
    i32::MAX - 1,
    i32::MAX,
];

fn random_u32(rng: &mut Rng) -> u32 {
    match rng.below(4) {
        0 => rng.next_u32(),
        1 => rng.below(65536),
        2 => rng.below(1 << 20),
        _ => U32_EDGES[rng.below(U32_EDGES.len() as u32) as usize]
            .wrapping_add(rng.below(5))
            .wrapping_sub(2),
    }
}

fn u32_pairs(seed: u64) -> Vec<(u32, u32)> {
    let mut v = Vec::new();
    for &a in U32_EDGES {
        for &b in U32_EDGES {
            v.push((a, b));
        }
    }
    let mut rng = Rng(seed);
    for _ in 0..4000 {
        v.push((random_u32(&mut rng), random_u32(&mut rng)));
    }
    v
}

fn i32_pairs(seed: u64) -> Vec<(i32, i32)> {
    let mut v = Vec::new();
    for &a in I32_EDGES {
        for &b in I32_EDGES {
            v.push((a, b));
        }
    }
    let mut rng = Rng(seed);
    for _ in 0..4000 {
        let mut one = || {
            let w = random_u32(&mut rng) as i32;
            if rng.below(2) == 0 {
                w
            } else {
                w.wrapping_neg()
            }
        };
        let (a, b) = (one(), one());
        v.push((a, b));
    }
    v
}

/// Every pair of values of a width of at most 16 bits, or the edges and random pairs.
fn narrow_pairs(bits: u32, seed: u64) -> Vec<(u32, u32)> {
    let max = (1u32 << bits) - 1;
    let mut v = Vec::new();
    if bits <= 8 {
        for a in 0..=max {
            for b in 0..=max {
                v.push((a, b));
            }
        }
    } else {
        let edges = [0, 1, 2, 255, 256, 257, 32767, 32768, 32769, 65534, 65535];
        for &a in &edges {
            for &b in &edges {
                v.push((a, b));
            }
        }
        let mut rng = Rng(seed);
        for _ in 0..4000 {
            let pick = |rng: &mut Rng| match rng.below(3) {
                0 => rng.below(max + 1),
                1 => rng.below(512),
                _ => max - rng.below(300),
            };
            v.push((pick(&mut rng), pick(&mut rng)));
        }
    }
    v
}

/// Run `name` on the pairs; returns the number of cases that fault.
fn bin_u32(name: &str, pairs: Vec<(u32, u32)>, f: impl Fn(u32, u32) -> Expect) -> usize {
    check(
        name,
        pairs
            .into_iter()
            .map(|(a, b)| (vec![u(a), u(b)], f(a, b)))
            .collect(),
    )
}

fn bin_i32(name: &str, pairs: Vec<(i32, i32)>, f: impl Fn(i32, i32) -> Expect) -> usize {
    check(
        name,
        pairs
            .into_iter()
            .map(|(a, b)| (vec![i(a), i(b)], f(a, b)))
            .collect(),
    )
}

fn fits(bits: u32, v: Option<u32>) -> Option<u32> {
    v.filter(|x| *x < (1 << bits))
}

#[test]
fn unsigned_32() {
    let p = || u32_pairs(0xfa17_0001);
    assert!(bin_u32("add_u32", p(), |a, b| overflow(a.checked_add(b), u)) > 0);
    assert!(bin_u32("sub_u32", p(), |a, b| overflow(a.checked_sub(b), u)) > 0);
    assert!(bin_u32("mul_u32", p(), |a, b| overflow(a.checked_mul(b), u)) > 0);
    assert_eq!(
        bin_u32("add_u32_w", p(), |a, b| Ok(u(a.wrapping_add(b)))),
        0
    );
}

#[test]
fn unsigned_narrow() {
    for (bits, add, sub, mul) in [
        (16, "add_u16", "sub_u16", "mul_u16"),
        (8, "add_u8", "sub_u8", "mul_u8"),
    ] {
        let p = || narrow_pairs(bits, 0xfa17_0002 + bits as u64);
        assert!(bin_u32(add, p(), |a, b| overflow(fits(bits, a.checked_add(b)), u)) > 0);
        assert!(bin_u32(sub, p(), |a, b| overflow(a.checked_sub(b), u)) > 0);
        assert!(bin_u32(mul, p(), |a, b| overflow(fits(bits, a.checked_mul(b)), u)) > 0);
    }
}

#[test]
fn signed_32() {
    let p = || i32_pairs(0xfa17_0003);
    assert!(bin_i32("add_i32", p(), |a, b| overflow(a.checked_add(b), i)) > 0);
    assert!(bin_i32("sub_i32", p(), |a, b| overflow(a.checked_sub(b), i)) > 0);
    assert!(bin_i32("mul_i32", p(), |a, b| overflow(a.checked_mul(b), i)) > 0);
    assert_eq!(
        bin_i32("mul_i32_w", p(), |a, b| Ok(i(a.wrapping_mul(b)))),
        0
    );
    let faults = check(
        "neg_i32",
        I32_EDGES
            .iter()
            .copied()
            .chain((0i32..3000).map(|k| k.wrapping_mul(0x9E37_79B1u32 as i32)))
            .map(|a| (vec![i(a)], overflow(a.checked_neg(), i)))
            .collect(),
    );
    assert!(faults > 0);
}

/// Division and remainder by zero fault in both modes. `MIN / -1` faults only in checked
/// mode, where it is an overflow; wrapping gives `MIN`. The remainder of `MIN` and `-1` is 0.
#[test]
fn division_and_remainder() {
    let zero = FaultKind::DivisionByZero;
    let up = || u32_pairs(0xfa17_0004);
    for name in ["div_u32", "div_u32_w"] {
        assert!(bin_u32(name, up(), |a, b| a.checked_div(b).map(u).ok_or(zero)) > 0);
    }
    for name in ["rem_u32", "rem_u32_w"] {
        assert!(bin_u32(name, up(), |a, b| a.checked_rem(b).map(u).ok_or(zero)) > 0);
    }
    let sp = || i32_pairs(0xfa17_0005);
    let checked = bin_i32("div_i32", sp(), |a, b| {
        if b == 0 {
            Err(zero)
        } else {
            overflow(a.checked_div(b), i)
        }
    });
    let wrapping = bin_i32("div_i32_w", sp(), |a, b| {
        if b == 0 {
            Err(zero)
        } else {
            Ok(i(a.wrapping_div(b)))
        }
    });
    // The cases that fault in checked mode and not in wrapping mode are those of `MIN / -1`.
    assert!(checked > wrapping);
    for name in ["rem_i32", "rem_i32_w"] {
        let n = bin_i32(name, sp(), |a, b| {
            if b == 0 {
                Err(zero)
            } else {
                Ok(i(a.wrapping_rem(b)))
            }
        });
        assert!(n > 0);
    }
}

/// A shift count is read as an unsigned word of the operand's width: a count of the width or
/// more shifts every bit out (an arithmetic shift fills with the sign), and nothing faults.
#[test]
fn shifts() {
    let p = || u32_pairs(0xfa17_0006);
    assert_eq!(
        bin_u32("shl_u32", p(), |a, b| Ok(u(if b < 32 {
            a << b
        } else {
            0
        }))),
        0
    );
    assert_eq!(
        bin_u32("shr_u32", p(), |a, b| Ok(u(if b < 32 {
            a >> b
        } else {
            0
        }))),
        0
    );
    let sp = || i32_pairs(0xfa17_0007);
    assert_eq!(
        bin_i32("shl_i32", sp(), |a, b| Ok(i(if (b as u32) < 32 {
            a << b
        } else {
            0
        }))),
        0
    );
    let sar = |a: i32, b: i32| {
        Ok(i(if (b as u32) < 32 {
            a >> b
        } else if a < 0 {
            -1
        } else {
            0
        }))
    };
    assert_eq!(bin_i32("shr_i32", sp(), sar), 0);
}

/// A failed `assert!` ends the invocation with the code of an assertion.
#[test]
fn failed_assertion() {
    let cases = [0, 1, 2, 65536, u32::MAX]
        .into_iter()
        .map(|a| {
            (
                vec![u(a)],
                if a == 0 {
                    Err(FaultKind::AssertFailed)
                } else {
                    Ok(u(a))
                },
            )
        })
        .collect();
    assert_eq!(check("assert_positive", cases), 1);
}

#[test]
fn bounded_products_preserve_faults() {
    let pairs = || u32_pairs(9901);
    assert_eq!(
        bin_u32("halves", pairs(), |a, b| Ok(u((a & 65535) * (b >> 16)))),
        0
    );
    assert!(
        bin_u32("wider", pairs(), |a, b| overflow(
            (a & 131071).checked_mul(b >> 16),
            u
        )) > 0
    );
    assert!(
        bin_u32("changed", pairs(), |a, b| overflow(
            a.checked_mul(b >> 16),
            u
        )) > 0
    );
    assert!(
        bin_u32("prior_div", pairs(), |a, b| {
            let x = a.checked_div(b).ok_or(FaultKind::DivisionByZero)?;
            Ok(u((x & 65535) * (b >> 16)))
        }) > 0
    );
    with_fixture("fault_ops.fe", |db, top| {
        let f = find_func(db, top, "halves").unwrap();
        let lowered = lower_function(db, f).unwrap();
        let (shader, _) = wgsl_roundtrip(&lowered.module);
        assert!(!shader.contains(" / "), "{shader}");
    });
}

#[test]
fn integer_identities_preserve_the_other_operand() {
    let unsigned = || {
        [0, 1, 17, u32::MAX]
            .map(|x| (vec![u(x)], Ok(u(x))))
            .to_vec()
    };
    assert_eq!(check("identities", unsigned()), 0);
    assert_eq!(check("identities_wrap", unsigned()), 0);
    let signed = [i32::MIN, -1, 0, 1, i32::MAX].map(|x| (vec![i(x)], Ok(i(x))));
    assert_eq!(check("identities_signed", signed.to_vec()), 0);
    assert_eq!(
        check(
            "left_sub",
            vec![
                (vec![u(0)], Ok(u(0))),
                (vec![u(1)], Err(FaultKind::Overflow))
            ]
        ),
        1
    );
    for name in ["identity_div", "zero_product"] {
        assert!(
            bin_u32(name, u32_pairs(9912), |a, b| {
                let quotient = a.checked_div(b).ok_or(FaultKind::DivisionByZero)?;
                Ok(u(if name == "identity_div" { quotient } else { 0 }))
            }) > 0
        );
    }
    assert!(
        bin_u32("identity_overflow", u32_pairs(9913), |a, b| overflow(
            a.checked_add(b),
            u
        )) > 0
    );
    with_fixture("fault_ops.fe", |db, top| {
        for name in ["identities", "identities_wrap", "identities_signed"] {
            let lowered = lower_function(db, find_func(db, top, name).unwrap()).unwrap();
            let (shader, _) = wgsl_roundtrip(&lowered.module);
            for op in [" + ", " - ", " * ", "fault = 17u"] {
                assert!(!shader.contains(op), "{name}: {shader}");
            }
        }
    });
}
