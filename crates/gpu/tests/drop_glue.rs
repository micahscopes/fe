mod common;

use ::common::compilation::Target;
use common::{device, find_func, wgsl_roundtrip, with_source};
use fe_gpu::gir::{FaultKind, Val};
use fe_gpu::interp::{Dispatch, EvalError, StageState, run, run_dispatch};
use fe_gpu::lower::{Options, lower_function, lower_scalar_kernel_with};
use std::collections::BTreeMap;

const SOURCE: &str = r#"
use core::ops::Drop
use std::gpu::{Invocation, WriteBuffer}

struct Guard { word: u32 }
impl Drop for Guard {
    fn drop(own self) { assert!(self.word != 0) }
}

struct Token {}
impl Drop for Token {
    fn drop(own self) { assert!(false) }
}

struct Nested { inner: (Token, u32) }
struct Plain { word: u32 }

struct Quiet {}
impl Drop for Quiet {
    fn drop(own self) {}
}

enum Payload {
    Empty,
    Live([Guard; 1]),
}

// The same recursive higher-kinded shape as the structure library, in a standalone fixture.
struct Par1<A> { a: A }
struct Pair<A> { a: A, b: A }
struct Comp<G: * -> *, F: * -> *, A> { inner: G<F<A>> }
type Ap<F: * -> *, A> = F<A>
recursive type fn LPow<H: * -> *, const N: usize>() -> (* -> *) {
    match N { 0 => Par1, _ => Comp<LPow<H, {N - 1}>, H> }
}
struct Computed<A> { shape: Ap<LPow<Pair, 3>, A> }

fn computed<A>(_ leaves: own Pair<Pair<Pair<A>>>) -> Computed<A> {
    Computed { shape: Comp { inner: Comp { inner: Comp { inner: Par1 { a: leaves } } } } }
}

fn hold<T>(_ value: own T) {}

pub fn computed_plain() uses (dst: mut WriteBuffer<1, u32>) {
    let first: u32 = 40
    let value = computed(Pair {
        a: Pair { a: Pair { a: first, b: 2 }, b: Pair { a: 3, b: 4 } },
        b: Pair { a: Pair { a: 5, b: 6 }, b: Pair { a: 7, b: 8 } },
    })
    dst.store(0, value.shape.inner.inner.inner.a.a.a.a + value.shape.inner.inner.inner.a.a.a.b)
}

pub fn computed_live() uses (dst: mut WriteBuffer<1, u32>) {
    let pair = Pair { a: Guard { word: 40 }, b: Guard { word: 2 } }
    let halves = Pair {
        a: pair,
        b: Pair { a: Guard { word: 3 }, b: Guard { word: 4 } },
    }
    let value = computed(Pair {
        a: halves,
        b: Pair {
            a: Pair { a: Guard { word: 5 }, b: Guard { word: 6 } },
            b: Pair { a: Guard { word: 7 }, b: Guard { word: 8 } },
        },
    })
    dst.store(0, value.shape.inner.inner.inner.a.a.a.a.word)
}

pub fn stage_live() uses (dst: mut WriteBuffer<1, u32>) {
    let guard = Guard { word: 0 }
    dst.store(0, 1)
}

pub fn stage_zero() uses (dst: mut WriteBuffer<1, u32>) {
    let token = Token {}
    dst.store(0, 1)
}

pub fn stage_nested() uses (dst: mut WriteBuffer<1, u32>) {
    let word: u32 = 1
    let nested = Nested { inner: (Token {}, word) }
    dst.store(0, word)
}

fn consume_live(_ guard: own Guard) {}
fn consume_zero(_ token: own Token) {}
fn consume_product(_ pair: own (Token, u32)) {}

pub fn call_live() uses (dst: mut WriteBuffer<1, u32>) {
    consume_live(Guard { word: 0 })
    dst.store(0, 1)
}

pub fn call_zero() uses (dst: mut WriteBuffer<1, u32>) {
    consume_zero(Token {})
    dst.store(0, 1)
}

pub fn call_product() uses (dst: mut WriteBuffer<1, u32>) {
    let word: u32 = 1
    consume_product((Token {}, word))
    dst.store(0, word)
}

pub fn call_closure() uses (dst: mut WriteBuffer<1, u32>) {
    let make_word = |word: u32| {
        let token = Token {}
        word
    }
    dst.store(0, make_word(1))
}

pub fn captured_token(_ n: u32) -> u32 {
    let token = Token {}
    let add = |word: u32| {
        let _view = ref token
        word + n
    }
    add(1)
}

fn slide(_ word: u32) -> ref u32 {
    yield ref word
    let token = Token {}
}

pub fn call_slide() uses (dst: mut WriteBuffer<1, u32>) {
    dst.store(0, slide(1))
}

pub fn overwrite_field() uses (dst: mut WriteBuffer<1, u32>) {
    let word: u32 = 1
    var pair = (Guard { word: 0 }, word)
    pair.0 = Guard { word: 2 }
    dst.store(0, pair.1)
}

pub fn move_identity(_ guard: own Guard) -> Guard { guard }
pub fn mixed_identity(_ pair: own (Token, u32)) -> (Token, u32) { pair }

pub fn temp() uses (dst: mut WriteBuffer<1, u32>) {
    let _ = Token {}
    dst.store(0, 1)
}

pub fn partial() uses (dst: mut WriteBuffer<1, u32>) {
    let pair = (Plain { word: 1 }, Guard { word: 2 })
    let moved = pair.0
    dst.store(0, moved.word)
}

pub fn branch_move(_ c: bool) -> Guard {
    let guard = Guard { word: 1 }
    if c { move_identity(guard) } else { Guard { word: 2 } }
}

pub fn looped() uses (dst: mut WriteBuffer<1, u32>) {
    for i in 0..2 {
        let token = Token {}
    }
    dst.store(0, 1)
}

pub fn early(_ c: bool) -> Guard {
    let guard = Guard { word: 1 }
    if c { return Guard { word: 2 } }
    guard
}

pub fn generic() { hold(Token {}) }
pub fn empty_drop() { let quiet = Quiet {} }
pub fn variant_array() { let payload = Payload::Live([Guard { word: 1 }]) }

pub fn fault_with_normal_drop(_ c: bool) -> u32 {
    let guard = Guard { word: 1 }
    assert!(c)
    1
}

pub fn fault_or_move(_ c: bool) -> Guard {
    let guard = Guard { word: 0 }
    assert!(c)
    guard
}

pub fn plain() uses (at: Invocation, dst: mut WriteBuffer<1, u32>) {
    if at.global_x() == 0 {
        let value = Plain { word: 41 }
        dst.store(0, value.word + 1)
    }
}
"#;

#[test]
fn drop_glue() {
    with_source("drop_glue.fe", SOURCE, Target::Gpu, |db, top| {
        let lower = |name| lower_function(db, find_func(db, top, name).expect("function"));
        for (name, expected) in [
            ("stage_live", "destroying `Guard`"),
            ("stage_zero", "destroying `Token`"),
            ("stage_nested", "destroying `Nested`"),
            ("call_live", "in callee `consume_live`: destroying `Guard`"),
            ("call_zero", "in callee `consume_zero`: destroying `Token`"),
            ("call_product", "in callee `consume_product`: destroying"),
            ("call_closure", "in callee `call_closure::closure at "),
            ("captured_token", "capture `token` (index 0)"),
            ("call_slide", "in callee `slide`: destroying `Token`"),
            ("overwrite_field", "destroying `Guard`"),
            ("temp", "destroying `Token`"),
            ("partial", "destroying `Guard`"),
            ("branch_move", "destroying `Guard`"),
            ("looped", "destroying `Token`"),
            ("early", "destroying `Guard`"),
            ("generic", "in callee `hold`: destroying `Token`"),
            ("empty_drop", "destroying `Quiet`"),
            ("variant_array", "destroying `Payload`"),
            ("computed_live", "destroying `Computed<Guard>`"),
            ("fault_with_normal_drop", "destroying `Guard`"),
        ] {
            let Err(diag) = lower(name) else {
                panic!("{name} lowered unexpectedly");
            };
            assert_eq!(diag.function, name);
            assert!(diag.message.contains(expected), "{diag}");
            let (_, location) = diag
                .message
                .split_once("requires unsupported drop glue at ")
                .and_then(|(_, location)| location.split_once("drop_glue.fe:"))
                .unwrap_or_else(|| panic!("missing drop location in {diag}"));
            let (line, column) = location.split_once(':').expect("line and column");
            let line: usize = line.parse().expect("line number");
            let column: usize = column
                .split_whitespace()
                .next()
                .unwrap()
                .parse()
                .expect("column number");
            let source_line = SOURCE.lines().nth(line - 1).expect("line in source");
            assert!(
                (1..=source_line.chars().count() + 1).contains(&column),
                "{diag}"
            );
            if name == "overwrite_field" {
                assert_eq!(source_line.trim(), "pair.0 = Guard { word: 2 }");
            }
            if name == "call_product" {
                assert!(
                    diag.message
                        .contains("erased product field 0 has unsupported drop glue"),
                    "{diag}"
                );
            }
            println!("{diag}");
        }

        let identity = lower_scalar_kernel_with(
            db,
            find_func(db, top, "move_identity").unwrap(),
            Options::default(),
        )
        .unwrap_or_else(|diag| panic!("{diag}"));
        let guard = Val::Struct(vec![Val::U32(0)]);
        assert_eq!(
            run(&identity.module, identity.root, vec![guard.clone()])
                .unwrap()
                .ret,
            Some(guard)
        );
        let (wgsl, _) = wgsl_roundtrip(&identity.module);
        let buffers = BTreeMap::from([(0, vec![0, 9]), (1, vec![u32::MAX; 3])]);
        let gpu = device::run_stage(&wgsl, &buffers, 1, 1, false);
        assert!(
            gpu.adapter.to_ascii_lowercase().contains("llvmpipe"),
            "{}",
            gpu.adapter
        );
        assert_eq!(gpu.output, [0, 9, u32::MAX]);
        println!(
            "move identity matched its input in the interpreter and on {}",
            gpu.adapter
        );

        let mixed = lower("mixed_identity").unwrap_or_else(|diag| panic!("{diag}"));
        // GIR gives the erased field a placeholder to keep the two field indices aligned.
        let pair = Val::Struct(vec![Val::U32(0), Val::U32(17)]);
        assert_eq!(
            run(&mixed.module, mixed.root, vec![pair.clone()])
                .unwrap()
                .ret,
            Some(pair)
        );

        let fault = lower("fault_or_move").unwrap_or_else(|diag| panic!("{diag}"));
        assert_eq!(
            run(&fault.module, fault.root, vec![Val::Bool(false)]).unwrap_err(),
            EvalError::Fault(FaultKind::AssertFailed.code()),
        );
        assert_eq!(
            run(&fault.module, fault.root, vec![Val::Bool(true)])
                .unwrap()
                .ret,
            Some(Val::Struct(vec![Val::U32(0)])),
        );
        println!("fault_or_move reported the assertion fault or returned the owned guard");

        for name in ["plain", "computed_plain"] {
            let stage = lower(name).unwrap_or_else(|diag| panic!("{diag}"));
            let (wgsl, _) = wgsl_roundtrip(&stage.module);
            let buffers = BTreeMap::from([(1, vec![u32::MAX; 2])]);
            let mut state = StageState {
                buffers: buffers.clone(),
                global_x: 0,
            };
            let expected = [42, u32::MAX];
            assert_eq!(
                run_dispatch(&stage.module, stage.root, &mut state, 64).unwrap(),
                Dispatch::Completed,
                "{name}"
            );
            assert_eq!(state.buffers[&1], expected, "{name}");
            let gpu = device::run_stage(&wgsl, &buffers, 1, 1, true);
            assert!(
                gpu.adapter.to_ascii_lowercase().contains("llvmpipe"),
                "{}",
                gpu.adapter
            );
            assert_eq!(gpu.status, Some(0), "{name}");
            assert_eq!(gpu.output, expected, "{name}");
            println!(
                "{name} stage produced {expected:?} in the interpreter and on {}",
                gpu.adapter
            );
        }
    });
}
