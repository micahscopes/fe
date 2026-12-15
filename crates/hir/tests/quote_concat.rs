//! `core::meta::append` shares its operands. These tests read the evaluated and
//! frozen lists directly: the order of the parts, the evaluator's charges for
//! left and balanced folds, and repeated doubling under a small step limit.
//! Provider-level admission is tested in the driver crate (`quote_concat.rs`).

use common::generation::FrozenCode;
use fe_hir::{
    analysis::{
        semantic::{
            CtfeConfig, EvalOutcome, GenericSubst, SemConstValue, const_computation_for_instance,
            eval_body_owner_const, force_const_computation, identity_semantic_instance_key,
        },
        ty::ty_check::BodyOwner,
    },
    test_db::{HirAnalysisTestDb, find_func},
};

const PRELUDE: &str = "use core::meta::{Code, Item, append, empty}\n";

/// `count` producer functions `t0`..: each quotes one function `m{n}`.
fn templates(count: usize) -> String {
    (0..count)
        .map(|n| {
            format!(
                "const fn t{n}() -> Code<Item> {{ quote {{ const fn m{n}() -> u256 {{ {n} }} }} }}\n"
            )
        })
        .collect()
}

/// A left fold: `((t0 + t1) + t2) + ..`.
fn left_fold(count: usize) -> String {
    let mut body =
        String::from("const fn left() -> Code<Item> {\n    let a1 = append(t0(), t1())\n");
    for n in 2..count {
        body += &format!("    let a{n} = append(a{}, t{n}())\n", n - 1);
    }
    body += &format!("    a{}\n}}\n", count - 1);
    body
}

/// A right fold: `t0 + (t1 + (t2 + ..))`.
fn right_fold(count: usize) -> String {
    let last = count - 2;
    let mut body = format!(
        "const fn right() -> Code<Item> {{\n    let r{last} = append(t{last}(), t{}())\n",
        count - 1
    );
    for n in (0..last).rev() {
        body += &format!("    let r{n} = append(t{n}(), r{})\n", n + 1);
    }
    body += "    r0\n}\n";
    body
}

/// A balanced fold over a power-of-two count, one level at a time.
fn balanced_fold(count: usize) -> String {
    assert!(count.is_power_of_two() && count >= 2);
    let mut body = String::from("const fn balanced() -> Code<Item> {\n");
    let mut level: Vec<String> = (0..count).map(|n| format!("t{n}()")).collect();
    let mut depth = 0;
    while level.len() > 1 {
        depth += 1;
        let mut next = Vec::new();
        for (index, pair) in level.chunks(2).enumerate() {
            let name = format!("b{depth}_{index}");
            body += &format!("    let {name} = append({}, {})\n", pair[0], pair[1]);
            next.push(name);
        }
        level = next;
    }
    body += &format!("    {}\n}}\n", level[0]);
    body
}

fn fold_source(count: usize) -> String {
    format!(
        "{PRELUDE}{}{}{}{}",
        templates(count),
        left_fold(count),
        right_fold(count),
        balanced_fold(count)
    )
}

fn owner<'db>(
    db: &'db HirAnalysisTestDb,
    module: fe_hir::hir_def::TopLevelMod<'db>,
    name: &str,
) -> BodyOwner<'db> {
    BodyOwner::Func(find_func(db, module, name), None)
}

/// The step limit below which the computation of `owner` fails, found by
/// bisection, so it is the number of steps the evaluator charges for it.
fn measured_steps<'db>(db: &'db HirAnalysisTestDb, owner: BodyOwner<'db>) -> usize {
    let request =
        const_computation_for_instance(db, identity_semantic_instance_key(db, owner), Vec::new());
    let ready = |limit: usize| {
        matches!(
            force_const_computation(
                db,
                request,
                CtfeConfig {
                    step_limit: limit,
                    ..CtfeConfig::default()
                },
            )
            .outcome,
            EvalOutcome::Ready(_)
        )
    };
    let (mut low, mut high) = (0, 8_000_000);
    assert!(ready(high), "the computation needs more than {high} steps");
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if ready(middle) {
            high = middle;
        } else {
            low = middle;
        }
    }
    high
}

fn frozen<'db>(db: &'db HirAnalysisTestDb, owner: BodyOwner<'db>) -> FrozenCode {
    let outcome =
        eval_body_owner_const(db, owner, GenericSubst::for_body_owner(db, owner, vec![])).outcome;
    let EvalOutcome::Ready(value) = outcome else {
        panic!("{outcome:?}")
    };
    let SemConstValue::ItemCode { code, .. } = value.value(db) else {
        panic!("{value:?}")
    };
    code.freeze(db, None).expect("a checked list freezes").0
}

/// The source offset of each part of a frozen concatenation, in order.
fn part_offsets(code: &FrozenCode) -> Vec<usize> {
    let FrozenCode::Concat { parts, .. } = code else {
        panic!("expected a concatenation, found {code:?}")
    };
    parts
        .iter()
        .map(|part| match part {
            FrozenCode::Template { quote_range, .. } => usize::from(quote_range.start()),
            other => panic!("a part must be a template, found {other:?}"),
        })
        .collect()
}

#[test]
fn left_right_and_balanced_folds_of_128_templates_give_the_same_ordered_parts() {
    const COUNT: usize = 128;
    let source = fold_source(COUNT);
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("folds.fe".into(), &source);
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    let expected: Vec<usize> = (0..COUNT)
        .map(|n| {
            source
                .find(&format!("quote {{ const fn m{n}() "))
                .expect("every template is in the source")
        })
        .collect();
    assert!(expected.windows(2).all(|pair| pair[0] < pair[1]));
    for name in ["left", "right", "balanced"] {
        let code = frozen(&db, owner(&db, module, name));
        assert_eq!(part_offsets(&code), expected, "{name} fold");
    }
}

#[test]
fn fold_charges_follow_the_expanded_node_sums_and_stay_under_the_default_limit() {
    // Each template quotation charges its syntax nodes, `n` of them, and each
    // `append` charges the sum of its operands' charged nodes plus one. For a
    // left fold of `k` parts the appends charge `n * (k(k+1)/2 - 1) + k(k-1)/2`;
    // for a balanced fold of `k = 2^m` parts they charge
    // `(n + 1) * m * k - (k - 1)`. Everything else the two programs do is
    // identical, so the measured difference fixes `n`, and it must come out the
    // same whole number for every `k`.
    let mut node_counts = Vec::new();
    for count in [16usize, 32, 64, 128] {
        let mut db = HirAnalysisTestDb::default();
        let file = db.new_stand_alone("costs.fe".into(), &fold_source(count));
        let (module, _) = db.top_mod(file);
        db.assert_no_diags(module);
        let left = measured_steps(&db, owner(&db, module, "left"));
        let right = measured_steps(&db, owner(&db, module, "right"));
        let balanced = measured_steps(&db, owner(&db, module, "balanced"));
        eprintln!("k = {count}: left {left} steps, right {right} steps, balanced {balanced} steps");
        assert!(left < CtfeConfig::default().step_limit);
        assert!(balanced < left && right < left + 1);

        let k = count as i64;
        let m = i64::from(count.trailing_zeros());
        let slope_left = k * (k + 1) / 2 - 1;
        let constant_left = k * (k - 1) / 2;
        let slope_balanced = m * k;
        let constant_balanced = m * k - (k - 1);
        let measured = left as i64 - balanced as i64;
        let slope = slope_left - slope_balanced;
        let constant = constant_left - constant_balanced;
        assert_eq!(
            (measured - constant) % slope,
            0,
            "k = {count}: the measured difference {measured} is not n * {slope} + {constant}"
        );
        node_counts.push((measured - constant) / slope);
    }
    assert!(node_counts[0] > 0, "{node_counts:?}");
    assert!(
        node_counts.iter().all(|n| *n == node_counts[0]),
        "the nodes charged per template differ between sizes: {node_counts:?}"
    );
}

fn doubling_source() -> String {
    format!(
        "{PRELUDE}{}\
const fn doubled(_ times: usize) -> Code<Item> {{
    var xs: Code<Item> = t0()
    var i: usize = 0
    while i < times {{
        xs = append(xs, xs)
        i = i + 1
    }}
    xs
}}
const fn ten() -> Code<Item> {{ doubled(10) }}
const fn forever() -> Code<Item> {{ doubled(10000) }}
",
        templates(1)
    )
}

#[test]
fn repeated_doubling_is_counted_and_ends_in_the_step_limit() {
    let source = doubling_source();
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("doubling.fe".into(), &source);
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    // Ten doublings of one template hold 1024 occurrences of one shared part.
    let ten = frozen(&db, owner(&db, module, "ten"));
    let FrozenCode::Concat { parts, .. } = &ten else {
        panic!("{ten:?}")
    };
    assert_eq!(parts.len(), 1024);
    // The first doubling wraps the template once for each operand; every later
    // doubling shares the nodes it already has.
    assert_eq!(parts.iter_distinct().count(), 2);
    assert_eq!(part_offsets(&ten), vec![part_offsets(&ten)[0]; 1024]);

    // A computation that doubles without end is stopped by the step charge,
    // whatever the limit: the charge is made before anything is expanded.
    let request = const_computation_for_instance(
        &db,
        identity_semantic_instance_key(&db, owner(&db, module, "forever")),
        Vec::new(),
    );
    for step_limit in [2_000, 20_000, CtfeConfig::default().step_limit, usize::MAX] {
        let outcome = force_const_computation(
            &db,
            request,
            CtfeConfig {
                step_limit,
                ..CtfeConfig::default()
            },
        )
        .outcome;
        assert!(
            matches!(outcome, EvalOutcome::Failed(_))
                && format!("{outcome:?}").contains("StepLimitExceeded"),
            "step limit {step_limit}: {outcome:?}"
        );
    }
    // The cost of ten doublings is the sum of the growing charges, so a limit
    // just below it fails and the measured value succeeds.
    let steps = measured_steps(&db, owner(&db, module, "ten"));
    assert!(steps > 1024, "{steps}");
}

#[test]
fn empty_operands_vanish_and_a_single_part_is_not_wrapped() {
    let source = format!(
        "{PRELUDE}{}\
const fn nothing() -> Code<Item> {{ append(empty<Item>(), empty<Item>()) }}
const fn only_left() -> Code<Item> {{ append(t0(), empty<Item>()) }}
const fn only_right() -> Code<Item> {{ append(empty<Item>(), t1()) }}
const fn around() -> Code<Item> {{ append(empty<Item>(), append(t0(), append(empty<Item>(), t1()))) }}
const fn same() -> Code<Item> {{ append(append(t0(), t1()), t2()) }}
const fn shifted() -> Code<Item> {{ append(t0(), append(t1(), t2())) }}
",
        templates(3)
    );
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("empties.fe".into(), &source);
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    let nothing = frozen(&db, owner(&db, module, "nothing"));
    assert!(matches!(nothing, FrozenCode::Empty { .. }), "{nothing:?}");
    for (name, template) in [("only_left", 0), ("only_right", 1)] {
        let code = frozen(&db, owner(&db, module, name));
        let FrozenCode::Template { quote_range, .. } = code else {
            panic!("{name}: {code:?}")
        };
        let at = source
            .find(&format!("quote {{ const fn m{template}() "))
            .unwrap();
        assert_eq!(usize::from(quote_range.start()), at, "{name}");
    }
    let offset = |n: usize| source.find(&format!("quote {{ const fn m{n}() ")).unwrap();
    let around = frozen(&db, owner(&db, module, "around"));
    assert_eq!(part_offsets(&around), [offset(0), offset(1)]);
    let (same, shifted) = (
        frozen(&db, owner(&db, module, "same")),
        frozen(&db, owner(&db, module, "shifted")),
    );
    assert_eq!(part_offsets(&same), [offset(0), offset(1), offset(2)]);
    assert_eq!(part_offsets(&same), part_offsets(&shifted));
}

/// The source offsets of the templates of a frozen list of any kind.
fn list_offsets(code: &FrozenCode) -> Vec<usize> {
    let parts = match code {
        FrozenCode::Concat { parts, .. } | FrozenCode::InitList(parts) => parts,
        other => panic!("expected a list, found {other:?}"),
    };
    parts
        .iter()
        .map(|part| match part {
            FrozenCode::Template { quote_range, .. } => usize::from(quote_range.start()),
            other => panic!("a part must be a template, found {other:?}"),
        })
        .collect()
}

#[test]
fn arm_where_type_and_init_lists_concatenate_in_order_whatever_the_association() {
    let source = "use core::meta::{Arm, Code, Init, Ty, TyList, Where, append, empty, push_init}
const fn a1() -> Code<Arm> { quote { 1 => 10 } }
const fn a2() -> Code<Arm> { quote { 2 => 20 } }
const fn a3() -> Code<Arm> { quote { 3 => 30 } }
const fn arms_left() -> Code<Arm> { append(append(a1(), a2()), a3()) }
const fn arms_right() -> Code<Arm> { append(a1(), append(empty<Arm>(), append(a2(), a3()))) }
const fn w1() -> Code<Where> { quote { where u8: Copy } }
const fn w2() -> Code<Where> { quote { where u16: Copy } }
const fn w3() -> Code<Where> { quote { where u32: Copy } }
const fn wheres_left() -> Code<Where> { append(append(w1(), w2()), w3()) }
const fn wheres_right() -> Code<Where> { append(w1(), append(w2(), append(w3(), empty<Where>()))) }
const fn t1() -> Code<TyList> { quote type { u8 } }
const fn t2() -> Code<TyList> { quote type { u16 } }
const fn t3() -> Code<TyList> { quote type { u32 } }
const fn tys_left() -> Code<TyList> { append(append(t1(), t2()), t3()) }
const fn tys_right() -> Code<TyList> { append(t1(), append(t2(), t3())) }
const fn i1() -> Code<Init> { push_init(empty<Init>(), quote { 1 }) }
const fn i2() -> Code<Init> { push_init(empty<Init>(), quote { 2 }) }
const fn i3() -> Code<Init> { push_init(empty<Init>(), quote { 3 }) }
const fn inits_left() -> Code<Init> { append(append(i1(), i2()), i3()) }
const fn inits_right() -> Code<Init> { append(i1(), append(i2(), i3())) }
const fn inits_pushed() -> Code<Init> { push_init(push_init(push_init(empty<Init>(), quote { 1 }), quote { 2 }), quote { 3 }) }
";
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("kinds.fe".into(), source);
    let (module, _) = db.top_mod(file);
    for (left, right, first) in [
        ("arms_left", "arms_right", "quote { 1 => 10 }"),
        ("wheres_left", "wheres_right", "quote { where u8: Copy }"),
        ("tys_left", "tys_right", "quote type { u8 }"),
        ("inits_left", "inits_right", "quote { 1 }"),
    ] {
        let (a, b) = (
            list_offsets(&frozen(&db, owner(&db, module, left))),
            list_offsets(&frozen(&db, owner(&db, module, right))),
        );
        assert_eq!(a.len(), 3, "{left}");
        assert!(a.windows(2).all(|pair| pair[0] < pair[1]), "{left}: {a:?}");
        assert_eq!(a, b, "{left} against {right}");
        // The list starts at its first written element.
        assert_eq!(a[0], source.find(first).unwrap(), "{left}");
    }
    // A list built by pushes holds the same three initializers in order.
    let pushed = list_offsets(&frozen(&db, owner(&db, module, "inits_pushed")));
    assert_eq!(pushed.len(), 3);
    assert!(
        pushed.windows(2).all(|pair| pair[0] < pair[1]),
        "{pushed:?}"
    );
}
