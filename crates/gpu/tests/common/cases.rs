//! Input cases and independent Rust oracles for the three kernels, shared by the
//! interpreter tests and the GPU run test. None of the oracles transcribes the Fe code.

use super::rng::Rng;
use super::vals::fixed_val;
use fe_gpu::gir::Val;
use num_bigint::BigUint;

/// One kernel call: the arguments in parameter order and the expected result as words.
pub struct Case {
    pub args: Vec<Val>,
    pub want: Vec<u32>,
}

impl Case {
    /// The arguments flattened to words: the layout of one `KernelInput` element in the
    /// entry wrapper (all fields are `u32` or arrays and structs of `u32`, alignment 4).
    pub fn input_words(&self) -> Vec<u32> {
        let mut out = Vec::new();
        for a in &self.args {
            a.words(&mut out);
        }
        out
    }
}

pub mod fixed_add {
    use super::*;

    pub const L: usize = 10;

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
            Fx {
                neg: a.neg,
                mag: (&a.mag + &b.mag) % modulus(),
            }
        } else if a.mag < b.mag {
            Fx {
                neg: b.neg,
                mag: &b.mag - &a.mag,
            }
        } else {
            Fx {
                neg: a.neg,
                mag: &a.mag - &b.mag,
            }
        }
    }

    fn raw_cases() -> Vec<(Vec<u32>, u32, Vec<u32>, u32)> {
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
            let b = if rng.below(8) == 0 {
                a.clone()
            } else {
                make(&mut rng)
            };
            out.push((a, rng.below(2), b, rng.below(2)));
        }
        out
    }

    pub fn cases() -> Vec<Case> {
        raw_cases()
            .into_iter()
            .map(|(da, sa, db, sb)| {
                let a = Fx {
                    neg: sa == 1,
                    mag: to_big(&da),
                };
                let b = Fx {
                    neg: sb == 1,
                    mag: to_big(&db),
                };
                let want = reference(&a, &b);
                let mut want_words = vec![want.neg as u32];
                want_words.extend(from_big(want.mag));
                Case {
                    args: vec![fixed_val(sa, &da), fixed_val(sb, &db)],
                    want: want_words,
                }
            })
            .collect()
    }
}

pub mod butterfly {
    use super::*;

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

    pub fn cases() -> Vec<Case> {
        let mut raw: Vec<(u64, u64, u64)> = Vec::new();
        let edge = [
            0,
            1,
            2,
            P - 1,
            P - 2,
            P / 2,
            P / 2 + 1,
            65535,
            65536,
            1 << 30,
            (1 << 31) - 1 - (1 << 27),
        ];
        for &a in &edge {
            for &b in &edge {
                for &w in &[0, 1, P - 1, 12345, 1 << 30] {
                    if a < P && b < P && w < P {
                        raw.push((a, b, w));
                    }
                }
            }
        }
        let mut rng = Rng(0xA0761D6478BD642F);
        while raw.len() < 1000 + 100 {
            raw.push((rng.next_u64() % P, rng.next_u64() % P, rng.next_u64() % P));
        }
        raw.into_iter()
            .map(|(a, b, w)| {
                let (s, d) = reference(a, b, w);
                Case {
                    args: vec![
                        Val::Struct(vec![Val::U32(a as u32), Val::U32(b as u32)]),
                        Val::U32(w as u32),
                    ],
                    want: vec![s as u32, d as u32],
                }
            })
            .collect()
    }
}

pub mod orbit_step {
    use super::*;

    pub const L: usize = 8;
    const FRAC: u32 = 13 * (L as u32 - 1); // 91 fractional bits

    #[derive(Clone, Debug)]
    struct Fx {
        neg: bool,
        mag: BigUint,
    }

    fn modulus() -> BigUint {
        BigUint::from(1u32) << (13 * L as u32)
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
            Fx {
                neg: a.neg,
                mag: (&a.mag + &b.mag) % modulus(),
            }
        } else if a.mag < b.mag {
            Fx {
                neg: b.neg,
                mag: &b.mag - &a.mag,
            }
        } else {
            Fx {
                neg: a.neg,
                mag: &a.mag - &b.mag,
            }
        }
    }

    fn neg(a: &Fx) -> Fx {
        Fx {
            neg: !a.neg,
            mag: a.mag.clone(),
        }
    }

    /// Product of magnitudes rounded to nearest with ties up, modulo 8192^8.
    fn mul(a: &Fx, b: &Fx) -> Fx {
        let p = &a.mag * &b.mag;
        let half = BigUint::from(1u32) << (FRAC - 1);
        Fx {
            neg: a.neg != b.neg,
            mag: ((p + half) >> FRAC) % modulus(),
        }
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
        Fx {
            neg: rng.below(2) == 1,
            mag: v >> drop,
        }
    }

    pub fn cases() -> Vec<Case> {
        let one = Fx {
            neg: false,
            mag: BigUint::from(1u32) << FRAC,
        };
        let two = Fx {
            neg: false,
            mag: BigUint::from(2u32) << FRAC,
        };
        let zero = Fx {
            neg: false,
            mag: BigUint::from(0u32),
        };
        let nzero = Fx {
            neg: true,
            mag: BigUint::from(0u32),
        };
        let max = Fx {
            neg: false,
            mag: modulus() - 1u32,
        };
        let tiny = Fx {
            neg: false,
            mag: BigUint::from(1u32),
        };
        let half = Fx {
            neg: true,
            mag: BigUint::from(1u32) << (FRAC - 1),
        };
        let edge = [zero, nzero, one.clone(), two, max, tiny, half];
        let mut raw: Vec<[Fx; 4]> = Vec::new();
        for a in &edge {
            for b in &edge {
                raw.push([a.clone(), b.clone(), b.clone(), a.clone()]);
            }
        }
        let mut rng = Rng(0xE7037ED1A0B428DB);
        while raw.len() < 1000 + 49 {
            let bits = [1u32, 2, 3, 13][rng.below(4) as usize];
            raw.push([
                rand_fx(&mut rng, bits),
                rand_fx(&mut rng, bits),
                rand_fx(&mut rng, 2),
                rand_fx(&mut rng, 2),
            ]);
        }
        raw.iter()
            .map(|c| {
                let (re, im, esc) = step(&c[0], &c[1], &c[2], &c[3]);
                let mut want = vec![re.neg as u32];
                want.extend(digits(re.mag.clone()));
                want.push(im.neg as u32);
                want.extend(digits(im.mag.clone()));
                want.push(esc);
                let z = Val::Struct(vec![fx_val(&c[0]), fx_val(&c[1]), Val::U32(0)]);
                let center = Val::Struct(vec![fx_val(&c[2]), fx_val(&c[3])]);
                Case {
                    args: vec![z, center],
                    want,
                }
            })
            .collect()
    }
}
