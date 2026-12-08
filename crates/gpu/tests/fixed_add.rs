mod common;

use common::rng::Rng;
use common::vals::{fixed_val, words};
use fe_gpu::interp::run;
use fe_gpu::lower::{Options, lower_function_with};
use num_bigint::BigUint;

const L: usize = 10;

#[derive(Clone, Debug)]
struct Fx {
    neg: bool,
    mag: BigUint,
}

fn modulus() -> BigUint {
    BigUint::from(8192u32).pow(L as u32)
}

fn to_big(d: &[u32]) -> BigUint {
    let mut v = BigUint::from(0u32);
    for x in d.iter().rev() {
        v = v * 8192u32 + *x;
    }
    v
}

fn from_big(mut v: BigUint) -> Vec<u32> {
    let mut out = Vec::new();
    for _ in 0..L {
        out.push((&v % 8192u32).to_u32_digits().first().copied().unwrap_or(0));
        v /= 8192u32;
    }
    out
}

/// The definition: same signs add magnitudes modulo 8192^10; opposite signs subtract
/// the smaller magnitude from the larger and take the larger one's sign (left on ties).
fn reference(a: &Fx, b: &Fx) -> Fx {
    if a.neg == b.neg {
        Fx { neg: a.neg, mag: (&a.mag + &b.mag) % modulus() }
    } else if a.mag < b.mag {
        Fx { neg: b.neg, mag: &b.mag - &a.mag }
    } else {
        Fx { neg: a.neg, mag: &a.mag - &b.mag }
    }
}

fn digits_of(f: &Fx) -> Vec<u32> {
    from_big(f.mag.clone())
}

fn cases() -> Vec<(Vec<u32>, u32, Vec<u32>, u32)> {
    let zero = vec![0u32; L];
    let max = vec![8191u32; L];
    let one = {
        let mut d = vec![0u32; L];
        d[0] = 1;
        d
    };
    let mut out = Vec::new();
    for (a, b) in [
        (&zero, &zero),
        (&max, &max),
        (&max, &one),
        (&one, &max),
        (&one, &one),
        (&max, &zero),
        (&zero, &max),
    ] {
        for sa in 0..2 {
            for sb in 0..2 {
                out.push((a.clone(), sa, b.clone(), sb));
            }
        }
    }
    // a carry that runs through every digit, and a borrow that does
    for k in 0..L {
        let mut a = vec![8191u32; L];
        for d in a.iter_mut().skip(k + 1) {
            *d = 0;
        }
        out.push((a.clone(), 0, one.clone(), 0));
        out.push((a.clone(), 1, one.clone(), 1));
        let mut hi = vec![0u32; L];
        hi[k] = 1;
        out.push((hi.clone(), 0, one.clone(), 1));
        out.push((one.clone(), 0, hi, 1));
    }
    // equal magnitudes with opposite signs: the left sign is kept (negative zero)
    out.push((max.clone(), 1, max.clone(), 0));
    out.push((max.clone(), 0, max.clone(), 1));
    let mut rng = Rng(0xD1B54A32D192ED03);
    while out.len() < 1000 + 80 {
        let make = |rng: &mut Rng| -> Vec<u32> {
            // mix of dense, sparse and near-extreme digits
            (0..L)
                .map(|_| match rng.below(4) {
                    0 => 0,
                    1 => 8191,
                    _ => rng.below(8192),
                })
                .collect()
        };
        let a = make(&mut rng);
        let b = if rng.below(8) == 0 { a.clone() } else { make(&mut rng) };
        out.push((a, rng.below(2), b, rng.below(2)));
    }
    out
}

#[test]
fn fixed_add() {
    common::with_fixture("fixed_add.fe", |db, top_mod| {
        let f = fe_gpu::lower::find_func(db, top_mod, "fixed_add").expect("fixed_add");
        for options in [
            Options { forward_temps: true, simplify: true },
            Options { forward_temps: false, simplify: false },
        ] {
            let lowered = lower_function_with(db, f, options).unwrap_or_else(|e| panic!("{e}"));
            let mut n = 0;
            for (da, sa, db_, sb) in cases() {
                let a = Fx { neg: sa == 1, mag: to_big(&da) };
                let b = Fx { neg: sb == 1, mag: to_big(&db_) };
                let want = reference(&a, &b);
                let mut want_words = vec![want.neg as u32];
                want_words.extend(digits_of(&want));
                let out = run(
                    &lowered.module,
                    lowered.root,
                    vec![fixed_val(sa, &da), fixed_val(sb, &db_)],
                )
                .unwrap_or_else(|e| panic!("run failed: {e}"));
                assert_eq!(
                    words(&out.ret.unwrap()),
                    want_words,
                    "a=({sa},{da:?}) b=({sb},{db_:?}) {options:?}"
                );
                n += 1;
            }
            eprintln!("fixed_add {options:?}: {n} cases ok");
            let (own, naga_text) = common::wgsl_roundtrip(&lowered.module);
            eprintln!("fixed_add {options:?}: own={} naga={}", own.len(), naga_text.len());
        }
    });
}
