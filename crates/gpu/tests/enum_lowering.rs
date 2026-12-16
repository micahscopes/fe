mod common;

use ::common::compilation::Target;
use common::{device, diagnostics_for, find_func, wgsl_roundtrip, with_source};
use fe_gpu::gir::{BinOp, Expr, FaultKind, Step, Stmt, Ty, Val, Var};
use fe_gpu::interp::{Dispatch, EvalError, StageState, run, run_dispatch};
use fe_gpu::lower::{Lowered, Options, lower_function_with, lower_scalar_kernel_with};
use std::collections::BTreeMap;

const SENTINEL: u32 = 0xDEAD_BEEF;

const SOURCE: &str = r#"
use core::{Option, Result}
use core::ops::Drop
use std::gpu::{BufferElement, Invocation, ReadBuffer, WriteBuffer}

struct Z {}
enum E { Unit, Empty(Z), Word(u32), Pair { a: u32, b: bool } }
const WORD: E = E::Word(7)
const PACKED: (E, u32) = (E::Word(7), 5)

fn identity<T>(_ x: own T) -> T { x }
fn unit() -> E { E::Unit }
fn empty() -> E { E::Empty(Z {}) }
fn word() -> E { E::Word(7) }
fn pair() -> E { E::Pair { a: 9, b: true } }
fn erase_pair() -> E {
    var e = pair()
    e = unit()
    e
}
fn replace_word() -> E {
    var e = word()
    e = unit()
    e = E::Word(13)
    e
}

fn classify(_ e: own E) -> u32 {
    match e {
        E::Unit => 10,
        E::Empty(_) => 20,
        E::Word(x) => 30 + x,
        E::Pair { a, b } => if b { 40 + a } else { 0 },
    }
}

fn wildcard(_ e: own E) -> u32 {
    match e {
        E::Word(x) => x,
        _ => 55,
    }
}

struct Wrapped { value: Result<u32, Option<u32>> }
impl Copy for Wrapped {}
fn apply<F: Fn(u32) -> u32>(_ f: F, _ x: u32) -> u32 uses F::E {
    f(x)
}

fn propagate(_ r: own Result<u32, Option<u32>>) -> Result<u32, Option<u32>> {
    let opt = r?
    Result::Ok(opt)
}

fn infallible(_ r: own Result<!, u32>) -> Result<!, u32> {
    let value = r?
    Result::Ok(value)
}

fn nested(_ r: own Result<u32, Option<u32>>, _ index: usize) -> u32 {
    let ws = [Wrapped { value: r }, Wrapped { value: Result::Err(42) }]
    let capture = ws[index]
    let f = |extra: u32| {
        match capture.value {
            Result::Ok(Option::Some(7 | 8)) => extra,
            Result::Ok(Option::Some(x)) => x,
            Result::Ok(Option::None) => 100,
            Result::Err(x) => 200 + x,
        }
    }
    apply(f, 7)
}

fn conditional(_ opt: Option<u32>, _ divisor: u32) -> u32 {
    if let Option::Some(x) = opt && x > 0 && 10 / divisor > x {
        x
    } else {
        100
    }
}

struct Cell { opt: Option<u32>, sibling: u32 }

fn mutable_payload(_ index: usize) -> u32 {
    var cells = [Cell { opt: Option::Some(7), sibling: 3 },
                 Cell { opt: Option::Some(42), sibling: 0 }]
    match cells[index].opt {
        Option::Some(mut x) => x = 11,
        Option::None => {},
    }
    let active = match cells[index].opt { Option::Some(x) => x, _ => 0 }
    let neighbor = match cells[1].opt { Option::Some(x) => x, _ => 0 }
    active * 100 + cells[index].sibling * 10 + neighbor
}

fn value_binding() -> u32 {
    let opt: Option<u32> = Option::Some(7)
    let local = match { opt } {
        Option::Some(var x) => {
            x = 11
            x
        },
        Option::None => 0,
    }
    match opt { Option::Some(x) => local * 10 + x, _ => 0 }
}

fn swap(_ iterations: u32) -> u32 {
    var a = unit()
    var b = word()
    var i: u32 = 0
    while i < iterations {
        let old = a
        a = b
        b = old
        i += 1
    }
    classify(a) * 100 + classify(b)
}

struct Owned { word: u32 }
enum Packet { Data { owned: Owned, keep: u32 }, Unit }
fn partial_move() -> u32 {
    let packet = Packet::Data { owned: Owned { word: 17 }, keep: 25 }
    match packet {
        Packet::Data { owned, ref keep } => {
            let part = identity(owned)
            part.word + keep
        },
        Packet::Unit => 0,
    }
}

enum Gap { Impossible(!, u64), Live(u32), Other }
enum Nested { Idle, Present(Gap) }
fn dormant_nested() -> Nested { Nested::Idle }
fn deep(_ index: usize) -> u32 {
    var values = [Nested::Present(Gap::Live(7)), Nested::Idle]
    match values[index] {
        Nested::Present(Gap::Live(mut word)) => word = 11,
        _ => {},
    }
    let active = match values[0] { Nested::Present(Gap::Live(word)) => word, _ => 0 }
    let neighbor: u32 = match values[1] { Nested::Idle => 2, _ => 0 }
    active * 10 + neighbor
}

enum One { Only }
fn one(_ x: own One) -> u32 { match x { One::Only => 5 } }
fn equal(_ a: Option<u32>, _ b: Option<u32>) -> bool { a == b }
fn opt2(_ x: Option<Option<u32>>) -> u32 {
    match x {
        Option::Some(Option::Some(value)) => value,
        Option::Some(Option::None) => 1,
        Option::None => 2,
    }
}
fn cap(_ opt: Option<u32>) -> u32 {
    let f = |extra: u32| match opt {
        Option::Some(word) => word + extra,
        Option::None => extra,
    }
    apply(f, 1)
}
fn tup(_ value: own (Option<u32>, u32)) -> (Option<u32>, u32) { value }
fn enum_result(_ value: u32) -> Option<u32> { Option::Some(value) }
fn enum_input(_ value: [Option<u32>; 1]) -> u32 { opt2(Option::Some(value[0])) }
fn int_match(_ value: u32) -> u32 {
    match value { 0 => 10, 1 => 20, _ => 30 }
}

fn enum_stop() -> ! { loop {} }
fn with_unreachable(_ value: Option<u32>) -> u32 {
    match value {
        Option::Some(word) => word,
        Option::None => enum_stop(),
    }
}
fn scalar_tail(_ input: u32) -> u32 {
    let value = if input == 0 { Option::None } else { Option::Some(input) }
    with_unreachable(value)
}

fn live() -> Gap { Gap::Live(7) }
fn other() -> Gap { Gap::Other }
fn exhaustive_gap(_ g: own Gap) -> u32 {
    var current = g
    match current { Gap::Live(x) => x, Gap::Other => 99 }
}
fn wildcard_gap(_ g: own Gap) -> u32 {
    match g { Gap::Live(x) => x, _ => 99 }
}
fn store_gap(_ g: own Gap) -> u32 {
    var current = g
    match current {
        Gap::Live(mut x) => {
            x = 15
            x
        },
        Gap::Other => 99,
    }
}
enum Void {}
enum Never { Impossible(!) }
fn empty_match(_ x: Void) -> u32 { match x {} }
fn impossible_match(_ x: Never) -> u32 { match x {} }

struct Guard { word: u32 }
struct Token {}
impl Drop for Guard { fn drop(own self) { assert!(self.word != 0) } }
impl Drop for Token { fn drop(own self) { assert!(false) } }
enum DropWord { Live(Guard), Empty }
enum DropZero { Live(Token), Empty }
enum DropHole { Impossible(!, Guard), Live(u32) }
fn move_word(_ x: own DropWord) -> DropWord { x }
fn move_zero(_ x: own DropZero) -> DropZero { x }
fn drop_word(_ x: own DropWord) {}
fn drop_zero(_ x: own DropZero) {}
fn drop_hole() -> u32 {
    let x = DropHole::Live(42)
    match x { DropHole::Live(word) => word }
}

fn projection(_ value: u32) -> ref u32 {
    ref value
}
fn slide(_ value: u32, _ state: mut [u32; 2]) -> ref u32 {
    yield ref value
    state[0] = 99
}
fn slide_refusal(_ value: u32) -> u32 {
    var state: [u32; 2] = [0, 0]
    let copied: u32 = slide(value, mut state)
    copied + state[0]
}
fn drop_slide(_ value: u32) -> ref u32 {
    let token = Token {}
    yield ref value
}
fn drop_slide_refusal(_ value: u32) -> u32 {
    drop_slide(value)
}
fn maybe_access(_ value: ref u32, _ some: bool) -> Option<ref u32> {
    if some { Option::Some(ref value) } else { Option::None }
}
fn reject_access(_ value: u32, _ some: bool) -> u32 {
    if let Option::Some(grant) = maybe_access(ref value, some) { grant } else { 0 }
}

enum FaultValue { Live { a: u32, b: u32 }, Idle }
impl Copy for FaultValue {}
fn divide(_ n: u32) -> u32 { 18 / n }
fn inc(_ n: u32) -> u32 { n + 1 }
fn produce(_ n: u32, _ x: u32, _ reverse: bool) -> FaultValue {
    if reverse {
        FaultValue::Live { a: inc(x), b: divide(n) }
    } else {
        FaultValue::Live { b: divide(n), a: inc(x) }
    }
}
fn read_fault(_ f: own FaultValue) -> u32 {
    match f { FaultValue::Live { a, b } => a * 100 + b, FaultValue::Idle => 99 }
}
enum Wide { Live(u64) }
fn reject_wide(_ x: own Wide) -> Wide { x }
fn reject_scalar(_ x: u64) -> u64 { x }
impl BufferElement for E {}
pub fn reject_buffer() uses (src: ReadBuffer<2, E>) {
    let _ = src.load(0)
}

struct Mock { data: [u32; 4] }
impl ReadBuffer<0, u32> for Mock {
    fn load(self, _ index: usize) -> u32 { self.data[index] }
    fn len(self) -> usize { 4 }
}
fn first() -> u32 uses (src: ReadBuffer<0, u32>) { src.load(0) }
fn reject_provider() -> u32 {
    var mock = Mock { data: [1, 2, 3, 4] }
    with (ReadBuffer<0, u32> = mock) { first() }
}

fn try_input() -> Result<u32, Option<u32>> { Result::Ok(Option::Some(7)) }

pub fn main() uses (at: Invocation, src: ReadBuffer<0, u32>, dst: mut WriteBuffer<1, u32>) {
    if at.global_x() != 0 { return }
    let mode = src.load(0)
    let divisor = src.load(1)
    let x = src.load(2)
    dst.store(0, 42)
    if mode == 0 {
        dst.store(1, classify(identity(unit())))
        dst.store(2, classify(identity(empty())))
        dst.store(3, classify(identity(word())))
        dst.store(4, classify(identity(pair())))
        dst.store(5, classify(WORD))
        dst.store(6, wildcard(PACKED.0) + PACKED.1)
        dst.store(7, wildcard(pair()))
        dst.store(8, nested(propagate(Result::Ok(Option::Some(7))), 0))
        dst.store(9, nested(propagate(Result::Ok(Option::None)), 0))
        dst.store(10, nested(propagate(Result::Err(9)), 0))
        dst.store(11, conditional(Option::None, 0))
        dst.store(12, conditional(Option::Some(2), 2))
        dst.store(13, mutable_payload(x as usize))
        dst.store(14, value_binding())
        dst.store(15, swap(3))
        dst.store(16, exhaustive_gap(live()))
        dst.store(17, wildcard_gap(other()))
        dst.store(18, drop_hole())
        let projected: u32 = projection(42)
        dst.store(19, projected)
        let ok = infallible(Result::Ok(43))
        dst.store(20, match ok { Result::Ok(value) => value })
        dst.store(21, partial_move())
        dst.store(22, classify(replace_word()))
    } else if mode == 4 {
        dst.store(1, 99)
    } else if mode == 5 {
        dst.store(1, wildcard_gap(live()))
    } else if mode == 6 {
        dst.store(1, exhaustive_gap(live()))
    } else if mode == 7 {
        dst.store(1, store_gap(live()))
    } else if mode == 8 {
        dst.store(1, nested(propagate(try_input()), 0))
    } else if mode == 9 {
        dst.store(1, one(One::Only))
        dst.store(2, deep(0))
        dst.store(3, deep(1))
        dst.store(4, if equal(Option::Some(divisor), Option::Some(x)) { 1 } else { 0 })
        dst.store(5, if equal(Option::Some(x), Option::None) { 1 } else { 0 })
        dst.store(6, if equal(Option::None, Option::None) { 1 } else { 0 })
        dst.store(7, opt2(Option::Some(Option::Some(7))))
        dst.store(8, opt2(Option::Some(Option::None)))
        dst.store(9, opt2(Option::None))
        dst.store(10, cap(Option::Some(7)))
        dst.store(11, cap(Option::None))
        let pair = tup((Option::Some(7), 42))
        dst.store(12, opt2(Option::Some(pair.0)))
        dst.store(13, pair.1)
        dst.store(14, int_match(0))
        dst.store(15, int_match(1))
        dst.store(16, int_match(x))
    } else if mode == 10 {
        dst.store(1, scalar_tail(x))
        dst.store(2, 99)
    } else {
        var f = FaultValue::Idle
        var i: u32 = 0
        while i < 2 {
            if i != 0 || mode != 3 {
                f = produce(divisor, x, mode == 2)
            }
            dst.store((1 + i) as usize, read_fault(f))
            i += 1
        }
        dst.store(3, 88)
    }
}
"#;

fn words(values: &[u32]) -> Vec<u32> {
    let mut result = vec![SENTINEL; 24];
    result[..values.len()].copy_from_slice(values);
    result
}

fn stage_case(lowered: &Lowered, wgsl: &str, input: [u32; 3], output: &[u32], status: u32) {
    let buffers = BTreeMap::from([(0, input.to_vec()), (1, words(&[]))]);
    let mut state = StageState {
        buffers: buffers.clone(),
        global_x: 0,
    };
    let dispatch = run_dispatch(&lowered.module, lowered.root, &mut state, 64).unwrap();
    let expected = if status == 0 {
        Dispatch::Completed
    } else {
        Dispatch::Faulted {
            code: status,
            invocation: 0,
        }
    };
    assert_eq!(dispatch, expected, "{input:?}");
    assert_eq!(state.buffers[&1], words(output), "{input:?}");
    let gpu = device::run_stage(wgsl, &buffers, 1, 1, true);
    assert!(
        gpu.adapter.to_ascii_lowercase().contains("llvmpipe"),
        "{}",
        gpu.adapter
    );
    assert_eq!(gpu.status, Some(status), "{input:?}");
    assert_eq!(gpu.output, words(output), "{input:?}");
    println!(
        "{input:?} matched {output:?} on GIR and {} (status {status})",
        gpu.adapter
    );
}

// Change the tag after match selection, immediately before an active-payload check.
// For the write case, choose the guard that precedes assignment to the payload slot.
fn invalidate_payload(stmts: &mut Vec<Stmt>, write: bool) -> bool {
    for i in 0..stmts.len() {
        if let Stmt::If {
            cond: Expr::Binary(BinOp::Ne, lhs, rhs),
            then,
            els,
        } = &stmts[i]
            && let Expr::Read(tag) = lhs.as_ref()
            && **rhs == Expr::ConstU32(1)
            && matches!(tag.var, Var::Local(_))
            && tag.path.last() == Some(&Step::Field(0))
            && then == &[Stmt::Fault(FaultKind::AssertFailed.code())]
            && els.is_empty()
        {
            let mut payload = tag.clone();
            *payload.path.last_mut().unwrap() = Step::Field(1);
            if !write
                || matches!(stmts.get(i + 1), Some(Stmt::Assign { place, .. }) if *place == payload)
            {
                stmts.insert(
                    i,
                    Stmt::Assign {
                        place: tag.clone(),
                        value: Expr::ConstU32(2),
                    },
                );
                return true;
            }
        }

        let changed = match &mut stmts[i] {
            Stmt::If { then, els, .. } => {
                invalidate_payload(then, write) || invalidate_payload(els, write)
            }
            Stmt::Loop { body } | Stmt::Block { body } => invalidate_payload(body, write),
            _ => false,
        };
        if changed {
            return true;
        }
    }
    false
}

fn replace_constructor_tag(stmts: &mut [Stmt], struct_id: usize, tag: u32) -> usize {
    let mut replacements = 0;
    for stmt in stmts {
        match stmt {
            Stmt::Assign {
                value: Expr::MakeStruct { id, fields },
                ..
            }
            | Stmt::Return(Some(Expr::MakeStruct { id, fields }))
                if *id == struct_id =>
            {
                fields[0] = Expr::ConstU32(tag);
                replacements += 1;
            }
            Stmt::If { then, els, .. } => {
                replacements += replace_constructor_tag(then, struct_id, tag);
                replacements += replace_constructor_tag(els, struct_id, tag);
            }
            Stmt::Loop { body } | Stmt::Block { body } => {
                replacements += replace_constructor_tag(body, struct_id, tag);
            }
            _ => {}
        }
    }
    replacements
}

// The source callee diverges. Force it to return to exercise the fault
// lowered for the normalized Unreachable at its caller's continuation.
fn force_unreachable(lowered: &mut Lowered) {
    let stop = lowered
        .module
        .functions
        .iter_mut()
        .find(|f| f.name == "enum_stop")
        .unwrap();
    stop.body = vec![Stmt::Return(None)];
}

#[test]
fn enum_lowering() {
    with_source("enum_lowering.fe", SOURCE, Target::Gpu, |db, top| {
        for options in [
            Options::default(),
            Options {
                forward_temps: false,
                simplify: false,
            },
        ] {
            let lower = |name| lower_function_with(db, find_func(db, top, name).unwrap(), options);
            let lower_kernel =
                |name| lower_scalar_kernel_with(db, find_func(db, top, name).unwrap(), options);

            for (name, tag, word, a, b) in [
                ("unit", 0, 0, 0, false),
                ("empty", 1, 0, 0, false),
                ("word", 2, 7, 0, false),
                ("pair", 3, 0, 9, true),
                ("erase_pair", 0, 0, 0, false),
                ("replace_word", 2, 13, 0, false),
            ] {
                let lowered = lower(name).unwrap_or_else(|e| panic!("{name}: {e}"));
                let expected = Val::Struct(vec![
                    Val::U32(tag),
                    Val::U32(0),
                    Val::U32(word),
                    Val::U32(a),
                    Val::Bool(b),
                ]);
                assert_eq!(
                    run(&lowered.module, lowered.root, vec![]).unwrap().ret,
                    Some(expected)
                );
                wgsl_roundtrip(&lowered.module);
            }
            for name in [
                "unit",
                "empty",
                "word",
                "pair",
                "erase_pair",
                "replace_word",
                "enum_result",
                "enum_input",
                "tup",
            ] {
                let Err(error) = lower_kernel(name) else {
                    panic!("{name} lowered as a scalar test kernel");
                };
                assert_eq!(error.function, name);
                assert!(
                    error.message.contains("enum_lowering.fe:")
                        && error
                            .message
                            .contains("enum values cannot be used in compute entry buffers"),
                    "{error}"
                );
            }
            wgsl_roundtrip(&lower("enum_result").unwrap().module);

            let dormant = lower("dormant_nested").unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(
                run(&dormant.module, dormant.root, vec![]).unwrap().ret,
                Some(Val::Struct(vec![
                    Val::U32(0),
                    Val::Struct(vec![Val::U32(0), Val::U32(0)]),
                ]))
            );
            wgsl_roundtrip(&dormant.module);

            for (name, expected) in [("live", vec![1, 7]), ("other", vec![2, 0])] {
                let lowered = lower(name).unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(
                    run(&lowered.module, lowered.root, vec![]).unwrap().ret,
                    Some(Val::Struct(expected.into_iter().map(Val::U32).collect()))
                );
            }
            for (name, message) in [
                ("empty_match", "inhabited"),
                ("impossible_match", "inhabited"),
                ("drop_word", "drop glue"),
                ("drop_zero", "drop glue"),
                ("reject_wide", "u64"),
                ("reject_scalar", "u64"),
                ("reject_buffer", "not a supported buffer element type"),
                ("reject_provider", "run-time data"),
                ("slide_refusal", "executable slide"),
                ("drop_slide_refusal", "drop glue"),
                ("reject_access", "single read-only projection"),
            ] {
                let Err(diag) = lower(name) else {
                    panic!("{name} lowered")
                };
                assert!(diag.message.contains(message), "{name}: {diag}");
                if name.starts_with("drop_") {
                    assert!(diag.message.contains("enum_lowering.fe:"), "{diag}");
                }
            }
            for (name, payload) in [
                ("move_word", Val::Struct(vec![Val::U32(5)])),
                ("move_zero", Val::U32(0)),
            ] {
                let lowered = lower(name).unwrap_or_else(|e| panic!("{name}: {e}"));
                let val = Val::Struct(vec![Val::U32(0), payload]);
                assert_eq!(
                    run(&lowered.module, lowered.root, vec![val.clone()])
                        .unwrap()
                        .ret,
                    Some(val)
                );
                wgsl_roundtrip(&lowered.module);
            }

            let lowered = lower("main").unwrap_or_else(|e| panic!("{e}"));
            assert!(lowered.manifest.as_ref().unwrap().status);
            let (wgsl, _) = wgsl_roundtrip(&lowered.module);
            let before_index = [42, 10, 20, 37, 49, 37, 12, 55, 7, 100, 209, 100, 2];
            stage_case(
                &lowered,
                &wgsl,
                [0, 0, 0],
                &[
                    42, 10, 20, 37, 49, 37, 12, 55, 7, 100, 209, 100, 2, 1172, 117, 3710, 7, 99,
                    42, 42, 43, 42, 43,
                ],
                0,
            );
            stage_case(
                &lowered,
                &wgsl,
                [0, 0, 2],
                &before_index,
                FaultKind::IndexOutOfBounds.code(),
            );
            stage_case(&lowered, &wgsl, [1, 2, 3], &[42, 409, 409, 88], 0);
            stage_case(&lowered, &wgsl, [1, 0, u32::MAX], &[42], 18);
            stage_case(&lowered, &wgsl, [2, 0, u32::MAX], &[42], 17);
            stage_case(&lowered, &wgsl, [3, 0, 3], &[42, 99], 18);
            stage_case(&lowered, &wgsl, [4, 0, u32::MAX], &[42, 99], 0);
            stage_case(&lowered, &wgsl, [7, 0, 0], &[42, 15], 0);
            stage_case(&lowered, &wgsl, [8, 0, 0], &[42, 7], 0);
            stage_case(
                &lowered,
                &wgsl,
                [9, 7, 7],
                &[42, 5, 112, 72, 1, 0, 1, 7, 1, 2, 8, 1, 7, 42, 10, 20, 30],
                0,
            );
            stage_case(
                &lowered,
                &wgsl,
                [9, 6, 7],
                &[42, 5, 112, 72, 0, 0, 1, 7, 1, 2, 8, 1, 7, 42, 10, 20, 30],
                0,
            );
            stage_case(&lowered, &wgsl, [10, 0, 7], &[42, 7, 99], 0);

            let code = FaultKind::Unreachable.code();
            assert_eq!(code, 2);
            assert_eq!(FaultKind::from_code(code), Some(FaultKind::Unreachable));
            let mut unreachable = lower("main").unwrap();
            force_unreachable(&mut unreachable);
            assert!(unreachable.module.may_fault()[unreachable.root]);
            let (wgsl, _) = wgsl_roundtrip(&unreachable.module);
            stage_case(&unreachable, &wgsl, [10, 0, 0], &[42], code);

            let mut scalar = lower_kernel("scalar_tail").unwrap();
            force_unreachable(&mut scalar);
            let (wgsl, _) = wgsl_roundtrip(&scalar.module);
            assert_eq!(
                run(&scalar.module, scalar.root, vec![Val::U32(0)]).unwrap_err(),
                EvalError::Fault(code)
            );
            assert_eq!(
                run(&scalar.module, scalar.root, vec![Val::U32(7)])
                    .unwrap()
                    .ret,
                Some(Val::U32(7))
            );
            let buffers = BTreeMap::from([(0, vec![0, 7]), (1, vec![SENTINEL; 2])]);
            let gpu = device::run_stage(&wgsl, &buffers, 1, 1, true);
            assert!(
                gpu.adapter.to_ascii_lowercase().contains("llvmpipe"),
                "{}",
                gpu.adapter
            );
            assert_eq!((gpu.output, gpu.status), (vec![SENTINEL, 7], Some(code)));

            let mut bad = lowered;
            for tag in [0, u32::MAX] {
                let live = bad
                    .module
                    .functions
                    .iter_mut()
                    .find(|f| f.name == "live")
                    .unwrap();
                let Some(Ty::Struct(id)) = live.ret else {
                    panic!("live layout")
                };
                assert_eq!(replace_constructor_tag(&mut live.body, id, tag), 1);
                let (wgsl, _) = wgsl_roundtrip(&bad.module);
                for mode in [5, 6] {
                    stage_case(&bad, &wgsl, [mode, 0, 0], &[42], 1);
                }
            }
            let input = bad
                .module
                .functions
                .iter_mut()
                .find(|f| f.name == "try_input")
                .unwrap();
            let Some(Ty::Struct(id)) = input.ret else {
                panic!("try input layout")
            };
            assert_eq!(replace_constructor_tag(&mut input.body, id, u32::MAX), 1);
            let (wgsl, _) = wgsl_roundtrip(&bad.module);
            stage_case(&bad, &wgsl, [8, 0, 0], &[42], 1);

            let mut bad = lower("main").unwrap();
            for (name, write) in [("exhaustive_gap", false), ("store_gap", true)] {
                let function = bad
                    .module
                    .functions
                    .iter_mut()
                    .find(|f| f.name == name)
                    .unwrap();
                assert!(
                    invalidate_payload(&mut function.body, write),
                    "{function:#?}"
                );
            }
            let (wgsl, _) = wgsl_roundtrip(&bad.module);
            for mode in [6, 7] {
                stage_case(&bad, &wgsl, [mode, 0, 0], &[42], 1);
            }
        }
    });

    for (arms, expected) in [
        ("Choice::First => 1", "non-exhaustive"),
        ("_ => 1, Choice::First => 2", "unreachable"),
    ] {
        let source = format!(
            "enum Choice {{ First, Second }}\nfn choose(_ x: Choice) -> u32 {{ match x {{ {arms} }} }}"
        );
        let diags = diagnostics_for("enum_patterns.fe", &source, Target::Gpu);
        assert!(diags.to_ascii_lowercase().contains(expected), "{diags}");
    }
}
