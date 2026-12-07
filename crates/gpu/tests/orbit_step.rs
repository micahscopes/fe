mod common;

use common::rng::Rng;
use common::vals::{fixed_val, words};
use fe_gpu::gir::Val;
use fe_gpu::interp::run;
use fe_gpu::lower::{Options, lower_function_with};
use num_bigint::BigUint;

const L: usize = 8;
const FRAC: u32 = 13 * (L as u32 - 1); // 91 fractional bits

#[derive(Clone, Debug)]
struct Fx {
    neg: bool,
    mag: BigUint,
}

fn modulus() -> BigUint {
    BigUint::from(1u32) << (13 * L as u32)
}

fn to_big(d: &[u32]) -> BigUint {
    d.iter().rev().fold(BigUint::from(0u32), |v, x| v * 8192u32 + *x)
}

fn digits(mut v: BigUint) -> Vec<u32> {
    (0..L)
        .map(|_| {
            let d = (&v % 8192u32).to_u32_digits().first().copied().unwrap_or(0);
            v /= 8192u32;
            d
        })
        .collect()
}

fn add(a: &Fx, b: &Fx) -> Fx {
    if a.neg == b.neg {
        Fx { neg: a.neg, mag: (&a.mag + &b.mag) % modulus() }
    } else if a.mag < b.mag {
        Fx { neg: b.neg, mag: &b.mag - &a.mag }
    } else {
        Fx { neg: a.neg, mag: &a.mag - &b.mag }
    }
}

fn neg(a: &Fx) -> Fx {
    Fx { neg: !a.neg, mag: a.mag.clone() }
}

/// Product of magnitudes rounded to nearest with ties up, modulo 8192^8.
fn mul(a: &Fx, b: &Fx) -> Fx {
    let p = &a.mag * &b.mag;
    let half = BigUint::from(1u32) << (FRAC - 1);
    Fx { neg: a.neg != b.neg, mag: ((p + half) >> FRAC) % modulus() }
}

fn exceeds_four(a: &Fx) -> bool {
    a.mag > (BigUint::from(4u32) << FRAC)
}

fn step(zr: &Fx, zi: &Fx, cr: &Fx, ci: &Fx) -> (Fx, Fx, u32) {
    let re = add(&add(&mul(zr, zr), &neg(&mul(zi, zi))), cr);
    let xy = mul(zr, zi);
    let im = add(&add(&xy, &xy), ci);
    let norm = add(&mul(&re, &re), &mul(&im, &im));
    let esc = exceeds_four(&norm) as u32;
    (re, im, esc)
}

fn fx_val(f: &Fx) -> Val {
    fixed_val(f.neg as u32, &digits(f.mag.clone()))
}

fn rand_fx(rng: &mut Rng, scale_bits: u32) -> Fx {
    // magnitudes up to about 2^scale_bits above the binary point, all fractional bits random
    let mut v = BigUint::from(0u32);
    for _ in 0..L {
        v = (v << 13) + rng.below(8192);
    }
    let drop = 13 * L as u32 - FRAC - scale_bits; // keep scale_bits integer bits
    Fx { neg: rng.below(2) == 1, mag: v >> drop }
}

#[test]
fn orbit_step() {
    common::with_fixture("orbit_step.fe", |db, top_mod| {
        let f = fe_gpu::lower::find_func(db, top_mod, "orbit_step").expect("orbit_step");
        let one = Fx { neg: false, mag: BigUint::from(1u32) << FRAC };
        let two = Fx { neg: false, mag: BigUint::from(2u32) << FRAC };
        let zero = Fx { neg: false, mag: BigUint::from(0u32) };
        let nzero = Fx { neg: true, mag: BigUint::from(0u32) };
        let max = Fx { neg: false, mag: modulus() - 1u32 };
        let tiny = Fx { neg: false, mag: BigUint::from(1u32) };
        let half = Fx { neg: true, mag: BigUint::from(1u32) << (FRAC - 1) };
        let edge = [zero, nzero, one.clone(), two, max, tiny, half];
        let mut cases: Vec<[Fx; 4]> = Vec::new();
        for a in &edge {
            for b in &edge {
                cases.push([a.clone(), b.clone(), b.clone(), a.clone()]);
            }
        }
        let mut rng = Rng(0xE7037ED1A0B428DB);
        while cases.len() < 1000 + 49 {
            let bits = [1u32, 2, 3, 13][rng.below(4) as usize];
            cases.push([
                rand_fx(&mut rng, bits),
                rand_fx(&mut rng, bits),
                rand_fx(&mut rng, 2),
                rand_fx(&mut rng, 2),
            ]);
        }
        let mut escapes = 0;
        for options in [
            Options { forward_temps: true, simplify: true },
            Options { forward_temps: false, simplify: false },
        ] {
            let lowered = lower_function_with(db, f, options).unwrap_or_else(|e| panic!("{e}"));
            escapes = 0;
            for c in &cases {
                let (re, im, esc) = step(&c[0], &c[1], &c[2], &c[3]);
                escapes += esc;
                let mut want = vec![re.neg as u32];
                want.extend(digits(re.mag.clone()));
                want.push(im.neg as u32);
                want.extend(digits(im.mag.clone()));
                want.push(esc);
                let z = Val::Struct(vec![fx_val(&c[0]), fx_val(&c[1]), Val::U32(0)]);
                let center = Val::Struct(vec![fx_val(&c[2]), fx_val(&c[3])]);
                let out = run(&lowered.module, lowered.root, vec![z, center])
                    .unwrap_or_else(|e| panic!("run failed: {e}"));
                assert_eq!(words(&out.ret.unwrap()), want, "case {c:?} {options:?}");
            }
            eprintln!(
                "orbit_step {options:?}: {} cases ok, {escapes} escape flags set",
                cases.len()
            );
            let (own, naga_text) = common::wgsl_roundtrip(&lowered.module);
            eprintln!("orbit_step {options:?}: own={} naga={}", own.len(), naga_text.len());
        }
        assert!(escapes > 0 && (escapes as usize) < cases.len(), "escape flag is exercised both ways");
    });
}
