//! End-to-end tests for `core::meta::append` through derive providers: a
//! provider may return a concatenation of item lists as its whole result, and
//! every list kind composes by `append` with the order, scoping and checks of a
//! single quotation. The evaluator-level tests are in `fe-hir`
//! (`crates/hir/tests/quote_concat.rs`).

use common::{
    InputDb,
    diagnostics::Severity,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::{
    analysis::{
        semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
        ty::ty_check::BodyOwner,
    },
    hir_def::Func,
};
use url::Url;

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn load(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "`{name}` must parse cleanly: {errors:?}");
    let url = Url::parse(&format!("file:///quote-concat-test/{name}.fe")).unwrap();
    db.workspace().update(db, url, source.to_owned())
}

fn diagnostics(db: &DriverDataBase, file: File) -> String {
    let ingot = db.top_mod(file).ingot(db);
    let hir = db.run_on_ingot(ingot);
    if hir.has_errors(db) {
        return hir.format_diags(db);
    }
    let semantic = db.mir_diagnostics_for_ingot(ingot);
    if semantic
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
    {
        return db.format_complete_diagnostics(&semantic);
    }
    String::new()
}

/// Prepares the derive requests of `source` and checks the result is clean.
fn accepted(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    let file = load(db, name, source);
    let prepared = prepare_file(db, file).unwrap_or_else(|err| {
        panic!(
            "unexpected generation error in {name}:\n{}",
            err.located(db)
        )
    });
    assert!(prepared, "`{name}` must observe a derive request");
    let diags = diagnostics(db, file);
    assert!(
        diags.is_empty(),
        "unexpected diagnostics in {name}:\n{diags}"
    );
    file
}

/// The report of a source refused while preparing or checking.
fn refused(db: &mut DriverDataBase, name: &str, source: &str) -> String {
    let file = load(db, name, source);
    match prepare_file(db, file) {
        Err(err) => err.located(db),
        Ok(_) => {
            let diags = diagnostics(db, file);
            assert!(!diags.is_empty(), "`{name}` must be refused");
            diags
        }
    }
}

/// The error lines of a report, without locations.
fn error_lines(report: &str) -> Vec<String> {
    let mut lines: Vec<String> = report
        .lines()
        .filter(|line| line.starts_with("error"))
        .map(str::to_owned)
        .collect();
    lines.sort();
    lines.dedup();
    lines
}

fn eval(db: &DriverDataBase, file: File, name: &str) -> String {
    let func: Func<'_> = db
        .top_mod(file)
        .all_funcs(db)
        .iter()
        .copied()
        .find(|func| {
            func.name(db)
                .to_opt()
                .is_some_and(|ident| ident.data(db) == name)
        })
        .unwrap_or_else(|| panic!("missing function `{name}`"));
    let owner = BodyOwner::Func(func, None);
    match eval_body_owner_const_with_args(
        db,
        owner,
        GenericSubst::for_body_owner(db, owner, Vec::new()),
        Vec::new(),
    )
    .outcome
    {
        EvalOutcome::Ready(value) => value.pretty_print(db),
        outcome => panic!("failed to evaluate `{name}`: {outcome:?}"),
    }
}

/// Two producers in different modules, each with a private helper of the same
/// name as one in the destination file. Each template must see its own.
const TWO_LISTS: &str = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, append, empty}

trait Pair {
    type A
    type B
    const fn first() -> u8
    const fn second() -> u8
}
mod left {
    use core::meta::{Code, Item}
    const fn base() -> u8 { 1 }
    pub const fn interface() -> Code<Item> { quote { type A = u8 } }
    pub const fn members() -> Code<Item> { quote { const fn first() -> u8 { base() } } }
}
mod right {
    use core::meta::{Code, Item}
    const fn base() -> u8 { 2 }
    pub const fn interface() -> Code<Item> { quote { type B = bool } }
    pub const fn members() -> Code<Item> { quote { const fn second() -> u8 { base() } } }
}
const fn base() -> u8 { 100 }

struct Joined {}
impl Derive<trait Pair> for Joined {
    const fn interface(_ ty: Type) -> Code<Item> { append(left::interface(), right::interface()) }
    const fn derive(_ ty: Type) -> Code<Item> { append(left::members(), right::members()) }
}
struct Padded {}
impl Derive<trait Pair> for Padded {
    const fn interface(_ ty: Type) -> Code<Item> {
        append(empty<Item>(), append(left::interface(), append(empty<Item>(), right::interface())))
    }
    const fn derive(_ ty: Type) -> Code<Item> {
        append(append(left::members(), empty<Item>()), right::members())
    }
}
struct S1 {}
struct S2 {}
impl Pair for S1 with (Joined)
impl Pair for S2 with (Padded)

const fn a_is_u8(_ x: <S1 as Pair>::A) -> u8 { x }
const fn b_is_bool(_ x: <S1 as Pair>::B) -> bool { x }
const fn padded_a_is_u8(_ x: <S2 as Pair>::A) -> u8 { x }
const fn padded_b_is_bool(_ x: <S2 as Pair>::B) -> bool { x }
const fn each_template_sees_its_own_helper() -> bool {
    <S1 as Pair>::first() == 1 && <S1 as Pair>::second() == 2
        && <S2 as Pair>::first() == 1 && <S2 as Pair>::second() == 2
}
"#;

#[test]
fn two_nonempty_top_level_item_lists_are_admitted_in_both_stages() {
    let mut db = new_db();
    let file = accepted(&mut db, "two_lists", TWO_LISTS);
    assert_eq!(eval(&db, file, "each_template_sees_its_own_helper"), "true");

    // The interface comes from the first list and the second list in order: A is
    // `u8` and B is `bool`, not the other way round.
    let swapped = TWO_LISTS.replace(
        "(_ x: <S1 as Pair>::B) -> bool { x }",
        "(_ x: <S1 as Pair>::B) -> u8 { x }",
    );
    let mut db = new_db();
    let report = refused(&mut db, "two_lists_wrong_b", &swapped);
    assert!(report.contains("error[8-0000]"), "{report}");
}

#[test]
fn a_concatenation_is_checked_as_a_single_quotation_is() {
    let base = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, append}

trait One {
    const fn first() -> u8
}
const fn good() -> Code<Item> { quote { const fn first() -> u8 { 1 } } }
const fn extra() -> Code<Item> { quote { const fn not_in_trait() -> u8 { 2 } } }
const fn nested_impl() -> Code<Item> { quote { impl One for u16 { const fn first() -> u8 { 3 } } } }
const fn both_in_one() -> Code<Item> {
    quote {
        const fn first() -> u8 { 1 }
        const fn not_in_trait() -> u8 { 2 }
    }
}
const fn impl_in_one() -> Code<Item> {
    quote {
        const fn first() -> u8 { 1 }
        impl One for u16 { const fn first() -> u8 { 3 } }
    }
}
struct Joined {}
struct Single {}
impl Derive<trait One> for Joined {
    const fn derive(_ ty: Type) -> Code<Item> { append(good(), PROVIDED) }
}
impl Derive<trait One> for Single {
    const fn derive(_ ty: Type) -> Code<Item> { SINGLE }
}
struct S1 {}
struct S2 {}
impl One for S1 with (Joined)
impl One for S2 with (Single)
"#;
    for (name, joined, single) in [
        ("extra_member", "extra()", "both_in_one()"),
        ("nested_impl", "nested_impl()", "impl_in_one()"),
    ] {
        let source = base.replace("PROVIDED", joined).replace("SINGLE", single);
        let mut db = new_db();
        let report = refused(&mut db, name, &source);
        let lines = error_lines(&report);
        assert!(!lines.is_empty(), "{report}");
        // Both providers are refused for the same reasons: every error that
        // the single quotation draws is drawn by the concatenation.
        let single_only = base
            .replace("append(good(), PROVIDED)", "SINGLE")
            .replace("SINGLE", single)
            .replace("impl One for S1 with (Joined)\n", "");
        let mut db = new_db();
        let alone = refused(&mut db, &format!("{name}_alone"), &single_only);
        for line in error_lines(&alone) {
            assert!(lines.contains(&line), "missing `{line}` in {report}");
        }
    }
}

fn many_source(count: usize) -> String {
    let members: String = (0..count)
        .map(|n| format!("    const fn m{n}() -> u256\n"))
        .collect();
    let templates: String = (0..count)
        .map(|n| {
            format!(
                "const fn t{n}() -> Code<Item> {{ quote {{ const fn m{n}() -> u256 {{ {n} }} }} }}\n"
            )
        })
        .collect();
    let mut left = String::from("        let a1 = append(t0(), t1())\n");
    for n in 2..count {
        left += &format!("        let a{n} = append(a{}, t{n}())\n", n - 1);
    }
    left += &format!("        a{}\n", count - 1);
    let mut balanced = String::new();
    let mut level: Vec<String> = (0..count).map(|n| format!("t{n}()")).collect();
    let mut depth = 0;
    while level.len() > 1 {
        depth += 1;
        let mut next = Vec::new();
        for (index, pair) in level.chunks(2).enumerate() {
            let name = format!("b{depth}_{index}");
            balanced += &format!("        let {name} = append({}, {})\n", pair[0], pair[1]);
            next.push(name);
        }
        level = next;
    }
    balanced += &format!("        {}\n", level[0]);
    let total = |ty: &str| {
        (0..count)
            .map(|n| format!("<{ty} as Many>::m{n}()"))
            .collect::<Vec<_>>()
            .join(" + ")
    };
    let expected: usize = (0..count).sum();
    let ordered = |ty: &str| {
        (0..count)
            .map(|n| format!("<{ty} as Many>::m{n}() == {n}"))
            .collect::<Vec<_>>()
            .join(" && ")
    };
    format!(
        r#"use core::derive::Derive
use core::meta::{{Code, Item, Type, append}}

trait Many {{
{members}}}
{templates}
struct Left {{}}
struct Balanced {{}}
impl Derive<trait Many> for Left {{
    const fn derive(_ ty: Type) -> Code<Item> {{
{left}    }}
}}
impl Derive<trait Many> for Balanced {{
    const fn derive(_ ty: Type) -> Code<Item> {{
{balanced}    }}
}}
struct L {{}}
struct B {{}}
impl Many for L with (Left)
impl Many for B with (Balanced)
const fn left_total() -> u256 {{ {left_total} }}
const fn balanced_total() -> u256 {{ {balanced_total} }}
const fn left_members_keep_their_values() -> bool {{ {left_ordered} }}
const fn balanced_members_keep_their_values() -> bool {{ {balanced_ordered} }}
const fn expected() -> u256 {{ {expected} }}
"#,
        left_total = total("L"),
        balanced_total = total("B"),
        left_ordered = ordered("L"),
        balanced_ordered = ordered("B"),
    )
}

#[test]
fn a_left_fold_and_a_balanced_fold_of_128_members_declare_the_same_members() {
    let mut db = new_db();
    let file = accepted(&mut db, "many_128", &many_source(128));
    let expected = eval(&db, file, "expected");
    assert_eq!(expected, "8128");
    assert_eq!(eval(&db, file, "left_total"), expected);
    assert_eq!(eval(&db, file, "balanced_total"), expected);
    assert_eq!(eval(&db, file, "left_members_keep_their_values"), "true");
    assert_eq!(
        eval(&db, file, "balanced_members_keep_their_values"),
        "true"
    );
}

#[test]
fn type_init_and_arm_lists_compose_by_append_in_order() {
    let source = r#"use core::derive::Derive
use core::meta::{Arm, Code, Init, Item, TyList, Type, append, empty, push_init}

trait Compose {
    type S
    const fn weigh() -> u256
    const fn pick(_ n: u256) -> u256
}
const fn pack(_ a: u256, _ b: u256, _ c: u256, _ d: u256) -> u256 { a * 1000 + b * 100 + c * 10 + d }

const fn tys() -> Code<TyList> {
    let a: Code<TyList> = quote type { u8 }
    let b: Code<TyList> = quote type { bool, u16 }
    let c: Code<TyList> = quote type { u32 }
    append(append(empty<TyList>(), append(a, b)), append(empty<TyList>(), c))
}
const fn tys_right() -> Code<TyList> {
    let a: Code<TyList> = quote type { u8 }
    let b: Code<TyList> = quote type { bool, u16 }
    let c: Code<TyList> = quote type { u32 }
    append(a, append(b, append(c, empty<TyList>())))
}
const fn inits() -> Code<Init> {
    let one = push_init(push_init(empty<Init>(), quote { 1 }), quote { 2 })
    let two = push_init(empty<Init>(), quote { 3 })
    let three = push_init(empty<Init>(), quote { 4 })
    append(append(one, two), append(empty<Init>(), three))
}
const fn arms() -> Code<Arm> {
    let one: Code<Arm> = quote { 1 => 10 }
    let two: Code<Arm> = quote { 2 => 20 }
    let three: Code<Arm> = quote { 3 => 30 }
    append(append(one, empty<Arm>()), append(two, three))
}

struct Left {}
struct Right {}
impl Derive<trait Compose> for Left {
    const fn interface(_ ty: Type) -> Code<Item> {
        let ts = tys()
        quote { type S = (${..ts}) }
    }
    const fn derive(_ ty: Type) -> Code<Item> {
        let xs = inits()
        let a = arms()
        quote {
            const fn weigh() -> u256 { pack(${..xs}) }
            const fn pick(_ n: u256) -> u256 { match n { ${..a}, _ => 0 } }
        }
    }
}
impl Derive<trait Compose> for Right {
    const fn interface(_ ty: Type) -> Code<Item> {
        let ts = tys_right()
        quote { type S = (${..ts}) }
    }
    const fn derive(_ ty: Type) -> Code<Item> {
        let xs = inits()
        let a = arms()
        quote {
            const fn weigh() -> u256 { pack(${..xs}) }
            const fn pick(_ n: u256) -> u256 { match n { ${..a}, _ => 0 } }
        }
    }
}
struct R1 {}
struct R2 {}
impl Compose for R1 with (Left)
impl Compose for R2 with (Right)

const fn left_types(_ x: <R1 as Compose>::S) -> (u8, bool, u16, u32) { x }
const fn right_types(_ x: <R2 as Compose>::S) -> (u8, bool, u16, u32) { x }
const fn all_agree() -> bool {
    <R1 as Compose>::pick(1) == 10 && <R1 as Compose>::pick(3) == 30 && <R1 as Compose>::pick(9) == 0
        && <R2 as Compose>::pick(2) == 20
}
const fn weighed() -> bool { <R1 as Compose>::weigh() == 1234 && <R2 as Compose>::weigh() == 1234 }
"#;
    let accepted_source = source;
    let mut db = new_db();
    let file = accepted(&mut db, "composition", accepted_source);
    assert_eq!(eval(&db, file, "all_agree"), "true");
    assert_eq!(eval(&db, file, "weighed"), "true");

    // Order is meaning: the same types in another order are another type.
    let reordered = source.replace(
        "const fn left_types(_ x: <R1 as Compose>::S) -> (u8, bool, u16, u32) { x }",
        "const fn left_types(_ x: <R1 as Compose>::S) -> (u32, u16, bool, u8) { x }",
    );
    let mut db = new_db();
    let report = refused(&mut db, "composition_reordered", &reordered);
    assert!(report.contains("error[8-0000]"), "{report}");
}

#[test]
fn where_lists_draw_the_same_errors_alone_and_concatenated() {
    // A where fragment cannot yet name the generic parameter of the member that
    // splices it, so both providers are refused. The concatenation must draw
    // exactly the errors that its single parts draw.
    let base = r#"use core::derive::Derive
use core::meta::{Code, Item, Type, Where, append, empty}

trait Keep {
    const fn keep<T: Copy + Clone>(_ x: T) -> T
}
const fn copy() -> Code<Where> { quote { where T: Copy } }
const fn clone() -> Code<Where> { quote { where T: Clone } }
struct Provider {}
impl Derive<trait Keep> for Provider {
    const fn derive(_ ty: Type) -> Code<Item> {
        let w = BOUNDS
        quote { const fn keep<T>(_ x: T) -> T where ${..w} { x } }
    }
}
struct S {}
impl Keep for S with (Provider)
"#;
    let report = |name: &str, bounds: &str| {
        let mut db = new_db();
        error_lines(&refused(&mut db, name, &base.replace("BOUNDS", bounds)))
    };
    let single = report("where_single", "copy()");
    let joined = report(
        "where_joined",
        "append(copy(), append(empty<Where>(), clone()))",
    );
    assert!(!single.is_empty());
    assert_eq!(single, joined);
}
