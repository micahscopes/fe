//! Browser timing control. The transform is the released library's dft.
use p3_baby_bear::BabyBear;
use p3_dft::{Radix2Bowers, Radix2Dit, TwoAdicSubgroupDft};
use p3_field::{AbstractField, PrimeField32};
use std::cell::RefCell;

thread_local! {
    static WORDS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    static DIT: Radix2Dit<BabyBear> = Radix2Dit::default();
}

#[unsafe(no_mangle)]
pub extern "C" fn words(n: usize) -> *mut u32 {
    WORDS.with_borrow_mut(|xs| {
        xs.resize(n, 0);
        xs.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn transform(method: u32) {
    WORDS.with_borrow_mut(|xs| {
        let input = xs.iter().map(|&x| BabyBear::from_wrapped_u32(x)).collect();
        let ys = match method {
            0 => DIT.with(|dft| dft.dft(input)),
            1 => Radix2Bowers.dft(input),
            _ => panic!("invalid control"),
        };
        for (x, y) in xs.iter_mut().zip(ys) {
            *x = y.as_canonical_u32();
        }
    });
}
