mod common;

use common::rng::Rng;
use common::vals::words;
use fe_gpu::gir::Val;
use fe_gpu::interp::run;
use fe_gpu::lower::{Options, lower_function_with};

const P: u64 = 2013265921;

fn pow_mod(mut b: u128, mut e: u128, m: u128) -> u128 {
    let mut r = 1u128;
    b %= m;
    while e > 0 {
        if e & 1 == 1 {
            r = r * b % m;
        }
        b = b * b % m;
        e >>= 1;
    }
    r
}

/// Montgomery product with R = 2^32: a*b*R^-1 mod p, from the definition.
fn mont_mul(a: u64, b: u64) -> u64 {
    let p = P as u128;
    let r_inv = pow_mod(1u128 << 32, p - 2, p); // p is prime
    ((a as u128 * b as u128 % p) * r_inv % p) as u64
}

fn reference(a: u64, b: u64, w: u64) -> (u64, u64) {
    let t = mont_mul(b, w);
    ((a + t) % P, (a + P - t) % P)
}

#[test]
fn butterfly() {
    common::with_fixture("butterfly.fe", |db, top_mod| {
        let f = fe_gpu::lower::find_func(db, top_mod, "butterfly").expect("butterfly");
        let mut cases: Vec<(u64, u64, u64)> = Vec::new();
        let edge = [0, 1, 2, P - 1, P - 2, P / 2, P / 2 + 1, 65535, 65536, 1 << 30, (1 << 31) - 1 - (1 << 27)];
        for &a in &edge {
            for &b in &edge {
                for &w in &[0, 1, P - 1, 12345, 1 << 30] {
                    if a < P && b < P && w < P {
                        cases.push((a, b, w));
                    }
                }
            }
        }
        let mut rng = Rng(0xA0761D6478BD642F);
        while cases.len() < 1000 + 100 {
            cases.push((
                rng.next_u64() % P,
                rng.next_u64() % P,
                rng.next_u64() % P,
            ));
        }
        for options in [
            Options { forward_temps: true, simplify: true },
            Options { forward_temps: false, simplify: false },
        ] {
            let lowered = lower_function_with(db, f, options).unwrap_or_else(|e| panic!("{e}"));
            for &(a, b, w) in &cases {
                let (s, d) = reference(a, b, w);
                let out = run(
                    &lowered.module,
                    lowered.root,
                    vec![
                        Val::Struct(vec![Val::U32(a as u32), Val::U32(b as u32)]),
                        Val::U32(w as u32),
                    ],
                )
                .unwrap_or_else(|e| panic!("run failed: {e}"));
                assert_eq!(
                    words(&out.ret.unwrap()),
                    vec![s as u32, d as u32],
                    "a={a} b={b} w={w} {options:?}"
                );
            }
            eprintln!("butterfly {options:?}: {} cases ok", cases.len());
            let (own, naga_text) = common::wgsl_roundtrip(&lowered.module);
            eprintln!("butterfly {options:?}: own={} naga={}", own.len(), naga_text.len());
        }
    });
}
