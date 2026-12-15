//! Frozen code lists are values of their elements: equality and hashing follow
//! the sequence of fragments with their origins, not the grouping of the
//! `append` calls that built the list. The charge the evaluator keeps for an
//! evaluated list is a separate field of that value and is left alone.

use std::hash::{Hash, Hasher};

use common::generation::FrozenCode;
use fe_hir::{
    analysis::{
        semantic::{
            CtfeConfig, EvalOutcome, GenericSubst, SemConstValue, const_computation_for_instance,
            eval_body_owner_const, force_const_computation, identity_semantic_instance_key,
        },
        ty::ty_check::BodyOwner,
    },
    core::meta::ItemCode,
    test_db::{HirAnalysisTestDb, find_func},
};
use rustc_hash::FxHasher;

const PRELUDE: &str = "use core::meta::{Code, Item, append, empty}\n";

/// `count` producers `t0`..: each quotes one function `m{n}`.
fn templates(count: usize) -> String {
    (0..count)
        .map(|n| {
            format!(
                "const fn t{n}() -> Code<Item> {{ quote {{ const fn m{n}() -> u256 {{ {n} }} }} }}\n"
            )
        })
        .collect()
}

fn owner<'db>(
    db: &'db HirAnalysisTestDb,
    module: fe_hir::hir_def::TopLevelMod<'db>,
    name: &str,
) -> BodyOwner<'db> {
    BodyOwner::Func(find_func(db, module, name), None)
}

/// The evaluated value of a constant function and its frozen form.
fn evaluate<'db>(db: &'db HirAnalysisTestDb, owner: BodyOwner<'db>) -> (ItemCode<'db>, FrozenCode) {
    let outcome =
        eval_body_owner_const(db, owner, GenericSubst::for_body_owner(db, owner, vec![])).outcome;
    let EvalOutcome::Ready(value) = outcome else {
        panic!("{outcome:?}")
    };
    let SemConstValue::ItemCode { code, .. } = value.value(db) else {
        panic!("{value:?}")
    };
    let frozen = code.freeze(db, None).expect("a checked list freezes").0;
    (code.clone(), frozen)
}

fn frozen<'db>(db: &'db HirAnalysisTestDb, owner: BodyOwner<'db>) -> FrozenCode {
    evaluate(db, owner).1
}

fn digest<T: Hash>(value: &T) -> u64 {
    let mut hasher = FxHasher::default();
    value.hash(&mut hasher);
    hasher.finish()
}

fn assert_same_value(name: &str, a: &FrozenCode, b: &FrozenCode) {
    assert!(a == b, "{name}: the frozen values must be equal");
    assert_eq!(digest(a), digest(b), "{name}: equal values must hash alike");
}

fn assert_different_value(name: &str, a: &FrozenCode, b: &FrozenCode) {
    assert!(a != b, "{name}: the frozen values must differ");
}

fn left_fold(count: usize) -> String {
    let mut body = String::from("const fn left() -> Code<Item> {\n    var xs = empty<Item>()\n");
    for n in 0..count {
        body += &format!("    xs = append(xs, t{n}())\n");
    }
    body + "    xs\n}\n"
}

fn right_fold(count: usize) -> String {
    let mut body = String::from("const fn right() -> Code<Item> {\n    var xs = empty<Item>()\n");
    for n in (0..count).rev() {
        body += &format!("    xs = append(t{n}(), xs)\n");
    }
    body + "    xs\n}\n"
}

/// A balanced fold by recursion over the index range.
const BALANCED: &str = "
const fn range(_ start: usize, _ end: usize) -> Code<Item> {
    if end - start == 1 {
        return pick(start)
    }
    let mid = (start + end) / 2
    append(range(start, mid), range(mid, end))
}
";

fn pick_function(count: usize) -> String {
    let mut body = String::from("const fn pick(_ n: usize) -> Code<Item> {\n");
    for n in 0..count - 1 {
        body += &format!("    if n == {n} {{ return t{n}() }}\n");
    }
    body + &format!("    t{}()\n}}\n", count - 1)
}

#[test]
fn left_right_and_balanced_folds_and_empty_operands_give_one_frozen_value() {
    const COUNT: usize = 24;
    let source = format!(
        "{PRELUDE}{}{}{}{}{BALANCED}\
const fn balanced() -> Code<Item> {{ range(0, {COUNT}) }}
const fn padded() -> Code<Item> {{ append(empty<Item>(), append(left(), empty<Item>())) }}
const fn padded_inside() -> Code<Item> {{
    append(append(empty<Item>(), range(0, 12)), append(empty<Item>(), range(12, {COUNT})))
}}
const fn tail_only() -> Code<Item> {{ append(range(0, {COUNT}), empty<Item>()) }}
",
        templates(COUNT),
        pick_function(COUNT),
        left_fold(COUNT),
        right_fold(COUNT),
    );
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("equality_folds.fe".into(), &source);
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    let left = frozen(&db, owner(&db, module, "left"));
    for name in ["right", "balanced", "padded", "padded_inside", "tail_only"] {
        let other = frozen(&db, owner(&db, module, name));
        assert_same_value(name, &left, &other);
    }
}

#[test]
fn a_different_order_or_origin_is_a_different_frozen_value() {
    // `same_a` and `same_b` are written alike at two places; `a` and `b` differ.
    let source = format!(
        "{PRELUDE}{}\
const fn same_a() -> Code<Item> {{ quote {{ const fn twin() -> u256 {{ 1 }} }} }}
const fn same_b() -> Code<Item> {{ quote {{ const fn twin() -> u256 {{ 1 }} }} }}
const fn forward() -> Code<Item> {{ append(t0(), append(t1(), t2())) }}
const fn forward_again() -> Code<Item> {{ append(append(t0(), t1()), t2()) }}
const fn swapped() -> Code<Item> {{ append(t1(), append(t0(), t2())) }}
const fn rotated() -> Code<Item> {{ append(t1(), append(t2(), t0())) }}
const fn short() -> Code<Item> {{ append(t0(), t1()) }}
const fn same_pair_a() -> Code<Item> {{ append(same_a(), same_a()) }}
const fn same_pair_ab() -> Code<Item> {{ append(same_a(), same_b()) }}
const fn same_pair_ab_regrouped() -> Code<Item> {{ append(append(same_a(), same_b()), empty<Item>()) }}
const fn same_pair_ba() -> Code<Item> {{ append(same_b(), same_a()) }}
",
        templates(3)
    );
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("equality_origin.fe".into(), &source);
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);
    let value = |name| frozen(&db, owner(&db, module, name));

    let forward = value("forward");
    assert_same_value("forward", &forward, &value("forward_again"));
    for name in ["swapped", "rotated", "short"] {
        assert_different_value(name, &forward, &value(name));
    }
    // Two fragments written alike at different places are different elements.
    let pair_ab = value("same_pair_ab");
    assert_same_value(
        "same_pair_ab_regrouped",
        &pair_ab,
        &value("same_pair_ab_regrouped"),
    );
    assert_different_value("same_pair_a", &pair_ab, &value("same_pair_a"));
    assert_different_value("same_pair_ba", &pair_ab, &value("same_pair_ba"));
}

#[test]
fn a_compressed_list_is_one_frozen_value_whatever_its_grouping() {
    // Ten doublings hold 1024 occurrences in 11 shared nodes. Each of the
    // functions builds its own nodes.
    let source = format!(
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
const fn whole() -> Code<Item> {{ doubled(10) }}
const fn halves() -> Code<Item> {{ append(doubled(9), doubled(9)) }}
const fn uneven() -> Code<Item> {{ append(append(doubled(9), doubled(8)), doubled(8)) }}
const fn uneven_right() -> Code<Item> {{ append(doubled(8), append(doubled(8), doubled(9))) }}
const fn shifted_front() -> Code<Item> {{ append(t0(), append(doubled(9), append(doubled(8), append(doubled(7), append(doubled(6), append(doubled(5), append(doubled(4), append(doubled(3), append(doubled(2), append(doubled(1), doubled(0))))))))))) }}
const fn longer() -> Code<Item> {{ append(doubled(10), t0()) }}
const fn tail_changed() -> Code<Item> {{ append(doubled(10), t1()) }}
",
        templates(2)
    );
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("equality_doubling.fe".into(), &source);
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);
    let value = |name| frozen(&db, owner(&db, module, name));

    let whole = value("whole");
    for name in ["halves", "uneven", "uneven_right"] {
        assert_same_value(name, &whole, &value(name));
    }
    // 1 + (2^9 + .. + 2^0) = 2^10 occurrences, with a single fragment at the
    // front, so every piece is shifted by one against the doubled list.
    assert_same_value("shifted_front", &whole, &value("shifted_front"));
    let longer = value("longer");
    assert_different_value("longer", &whole, &longer);
    assert_different_value("tail_changed", &longer, &value("tail_changed"));
}

#[test]
fn evaluated_lists_keep_their_own_charge_in_their_value() {
    // The frozen value is the code alone. An evaluated list also carries the
    // number of nodes the evaluator charged for it, and that number stays part
    // of its equality: a list with an empty operand appended has the same
    // parts and a different charge, so the two evaluated values stay apart
    // while their frozen values are one.
    let source = format!(
        "{PRELUDE}{}\
const fn plain() -> Code<Item> {{ append(t0(), t1()) }}
const fn padded() -> Code<Item> {{ append(append(t0(), t1()), empty<Item>()) }}
const fn left() -> Code<Item> {{ append(append(t0(), t1()), t2()) }}
const fn right() -> Code<Item> {{ append(t0(), append(t1(), t2())) }}
",
        templates(3)
    );
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("equality_charge.fe".into(), &source);
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    let (plain_code, plain) = evaluate(&db, owner(&db, module, "plain"));
    let (padded_code, padded) = evaluate(&db, owner(&db, module, "padded"));
    assert_same_value("padded", &plain, &padded);
    assert!(
        plain_code != padded_code,
        "an extra append is charged, so the evaluated values differ"
    );

    // Same number of appends, so the same charge: the evaluated values are
    // one value whatever the grouping.
    let (left_code, left) = evaluate(&db, owner(&db, module, "left"));
    let (right_code, right) = evaluate(&db, owner(&db, module, "right"));
    assert_same_value("right", &left, &right);
    assert!(left_code == right_code);
    assert_eq!(digest(&left_code), digest(&right_code));

    // The charge of the whole computation is the evaluator's own accounting
    // and does not depend on equality: the two groupings are charged for
    // exactly what each one does.
    let charge = |name| {
        let request = const_computation_for_instance(
            &db,
            identity_semantic_instance_key(&db, owner(&db, module, name)),
            Vec::new(),
        );
        let ready = |limit: usize| {
            matches!(
                force_const_computation(
                    &db,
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
        let (mut low, mut high) = (0, 1_000_000);
        assert!(ready(high));
        while high - low > 1 {
            let middle = low + (high - low) / 2;
            if ready(middle) {
                high = middle;
            } else {
                low = middle;
            }
        }
        high
    };
    let (plain_steps, padded_steps) = (charge("plain"), charge("padded"));
    eprintln!("charges: plain {plain_steps}, padded {padded_steps}");
    assert!(plain_steps < padded_steps, "an extra append is charged");
}

/// The smallest step limit under which the computation of `owner` succeeds.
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
    let (mut low, mut high) = (0, 1_000_000);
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

#[test]
fn a_list_never_has_more_occurrences_than_the_steps_charged_for_it() {
    // The comparison of two code lists costs at most a constant times their
    // length, which is only a bound because the evaluator has charged the
    // length. Here the charge is read from the step limit that the computation
    // needs: it must cover every occurrence of the list it returns, and a limit
    // below the occurrences must refuse the computation.
    let source = format!(
        "{PRELUDE}{}{}\
const fn doubled(_ times: usize) -> Code<Item> {{
    var xs: Code<Item> = t0()
    var i: usize = 0
    while i < times {{
        xs = append(xs, xs)
        i = i + 1
    }}
    xs
}}
const fn whole() -> Code<Item> {{ doubled(10) }}
const fn halves() -> Code<Item> {{ append(doubled(9), doubled(9)) }}
",
        templates(24),
        left_fold(24),
    );
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("equality_charge_cover.fe".into(), &source);
    let (module, _) = db.top_mod(file);
    db.assert_no_diags(module);

    for (name, expected) in [("left", 24), ("whole", 1024), ("halves", 1024)] {
        let owner = owner(&db, module, name);
        let FrozenCode::Concat { parts, .. } = frozen(&db, owner) else {
            panic!("{name} must be a list");
        };
        assert_eq!(parts.len(), expected, "{name}");
        let steps = measured_steps(&db, owner);
        eprintln!("{name}: {} occurrences, {steps} steps", parts.len());
        assert!(
            parts.len() <= steps,
            "{name}: {} occurrences were produced for {steps} steps",
            parts.len()
        );
        // A budget smaller than the number of occurrences refuses the list.
        let request = const_computation_for_instance(
            &db,
            identity_semantic_instance_key(&db, owner),
            Vec::new(),
        );
        let outcome = force_const_computation(
            &db,
            request,
            CtfeConfig {
                step_limit: parts.len() - 1,
                ..CtfeConfig::default()
            },
        )
        .outcome;
        assert!(
            matches!(outcome, EvalOutcome::Failed(_))
                && format!("{outcome:?}").contains("StepLimitExceeded"),
            "{name}: {outcome:?}"
        );
    }
}
