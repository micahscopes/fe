use common::{
    InputDb,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{
    DriverDataBase,
    generation::{GenerationError, prepare_file},
};
use hir::analysis::{
    semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
    ty::ty_check::BodyOwner,
};
use url::Url;

const AUTHORED: &str = "
pub trait Flag { const fn value() -> u256 }
pub trait From<T> { const fn value() -> u256 }
pub struct Host {}
pub struct Wrap<T> { pub value: T }
";

fn program(items: &str, consumers: &str) -> String {
    format!(
        "
use core::meta::{{Code, Generate, Item}}
{AUTHORED}
pub struct Provider {{}}
impl Generate for Provider {{
    const fn generate() -> Code<Item> {{
        quote {{
            {items}
        }}
    }}
}}
pub mod numbers with (Provider)
{consumers}
"
    )
}

fn check(source: &str) -> (DriverDataBase, File, String) {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();

    let (_, parse_errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(parse_errors.is_empty(), "{parse_errors:?}\n{source}");
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///generated-impl-locality/input.fe").unwrap(),
        source.to_owned(),
    );
    let diagnostics = match prepare_file(&mut db, file) {
        Ok(_) => db
            .run_on_ingot(db.top_mod(file).ingot(&db))
            .format_diags(&db),
        Err(error) => db.format_complete_diagnostics(
            &GenerationError::merged_errors([&error])
                .into_iter()
                .flat_map(|error| error.complete_diagnostics(&db))
                .collect::<Vec<_>>(),
        ),
    };
    (db, file, diagnostics)
}

fn assert_answer(items: &str, expression: &str) {
    let source = program(
        items,
        &format!("pub const fn answer() -> u256 {{ {expression} }}"),
    );
    let (db, file, diagnostics) = check(&source);
    assert!(diagnostics.is_empty(), "{diagnostics}");
    assert_evaluates_to_one(&db, file);
}

fn assert_evaluates_to_one(db: &DriverDataBase, file: File) {
    let answer = db
        .top_mod(file)
        .all_funcs(db)
        .iter()
        .copied()
        .find(|func| {
            func.name(db)
                .to_opt()
                .is_some_and(|name| name.data(db) == "answer")
        })
        .unwrap();
    let owner = BodyOwner::Func(answer, None);
    let result = eval_body_owner_const_with_args(
        db,
        owner,
        GenericSubst::for_body_owner(db, owner, Vec::new()),
        Vec::new(),
    );
    match result.outcome {
        EvalOutcome::Ready(value) => assert_eq!(value.pretty_print(db), "1"),
        other => panic!("unexpected evaluation result: {other:?}"),
    }
}

fn assert_locality_error(source: &str) {
    let (_, _, diagnostics) = check(source);
    assert!(
        diagnostics.contains("19-0000")
            && diagnostics.contains("implementation must belong to this request"),
        "{diagnostics}\n{source}",
    );
}

#[test]
fn implementation_ownership_and_selection_accepts_rigid_inputs() {
    for (items, expression) in [
        (
            "pub struct S {}\nimpl Flag for S { const fn value() -> u256 { 1 } }",
            "<numbers::S as Flag>::value()",
        ),
        (
            "pub trait Local { const fn value() -> u256 }\nimpl Local for Host { const fn value() -> u256 { 1 } }",
            "<Host as numbers::Local>::value()",
        ),
        (
            "pub struct S {}\nimpl From<S> for u256 { const fn value() -> u256 { 1 } }",
            "<u256 as From<numbers::S>>::value()",
        ),
        (
            "pub struct S {}\nimpl Flag for Wrap<S> { const fn value() -> u256 { 1 } }",
            "<Wrap<numbers::S> as Flag>::value()",
        ),
        (
            "pub struct S {}\ntype Alias = Wrap<S>\nimpl Flag for Alias { const fn value() -> u256 { 1 } }",
            "<Wrap<numbers::S> as Flag>::value()",
        ),
        (
            "pub struct S {}\nimpl S { pub const fn value() -> u256 { 1 } }",
            "numbers::S::value()",
        ),
    ] {
        assert_answer(items, expression);
    }
}

#[test]
fn implementation_ownership_and_selection_rejects_unowned_inputs() {
    for items in [
        "impl Flag for Host { const fn value() -> u256 { 1 } }",
        "impl Host { pub const fn value() -> u256 { 1 } }",
        "type Alias = Host\nimpl Flag for Alias { const fn value() -> u256 { 1 } }",
        "impl From<u8> for u256 { const fn value() -> u256 { 1 } }",
        "pub trait Local {}\nimpl<T> Flag for T where T: Local { const fn value() -> u256 { 1 } }",
        "pub struct S {}\ntype Ignore<T> = Host\nimpl Flag for Ignore<S> { const fn value() -> u256 { 1 } }",
        "pub struct S {}\ntrait Pick { type Out }\nimpl Pick for S { type Out = S }\nimpl Flag for <S as Pick>::Out { const fn value() -> u256 { 1 } }",
    ] {
        assert_locality_error(&program(items, ""));
    }
}

#[test]
fn implementation_ownership_and_selection_rejects_a_sibling_request_witness() {
    let source = program(
        "pub struct S {}",
        "
pub struct Other {}
impl Generate for Other {
    const fn generate() -> Code<Item> {
        quote { impl Flag for numbers::S { const fn value() -> u256 { 1 } } }
    }
}
pub mod other with (Other)
",
    );
    assert_locality_error(&source);
}

#[test]
fn implementation_ownership_and_selection_checks_authored_overlap() {
    let source = program(
        "pub struct S {}\nimpl Flag for S { const fn value() -> u256 { 1 } }",
        "impl Flag for numbers::S { const fn value() -> u256 { 2 } }",
    );
    let (_, _, diagnostics) = check(&source);
    assert_eq!(
        diagnostics
            .matches("conflicting trait implementations")
            .count(),
        1,
        "{diagnostics}"
    );
    assert!(diagnostics.contains("impl Flag for S"), "{diagnostics}");
    assert!(
        diagnostics.contains("impl Flag for numbers::S"),
        "{diagnostics}"
    );
}

#[test]
fn implementation_ownership_and_selection_preserves_ordinary_orphans() {
    let declarations = "
pub struct S {}
impl core::ops::Add<S> for u256 {
    fn add(own self, _ other: own S) -> u256 { self }
}
";
    let (_, _, generated) = check(&program(declarations, ""));
    let (_, _, handwritten) = check(declarations);
    for diagnostics in [generated, handwritten] {
        assert!(
            diagnostics.contains("external trait cannot be implemented for external type"),
            "{diagnostics}",
        );
    }
}

#[test]
fn implementation_ownership_and_selection_preserves_ordinary_trait_members() {
    let default = "
pub trait DefaultValue {
    const fn value() -> u256 { 1 }
}
";
    let declarations = "pub struct S {}\nimpl DefaultValue for S {}";
    for source in [
        program(
            declarations,
            &format!(
                "{default}\npub const fn answer() -> u256 {{ <numbers::S as DefaultValue>::value() }}"
            ),
        ),
        format!(
            "{default}\n{declarations}\npub const fn answer() -> u256 {{ <S as DefaultValue>::value() }}"
        ),
    ] {
        let (db, file, diagnostics) = check(&source);
        assert!(diagnostics.is_empty(), "{diagnostics}");
        assert_evaluates_to_one(&db, file);
    }

    let incomplete = "pub struct S {}\nimpl Flag for S {}";
    let (_, _, generated) = check(&program(incomplete, ""));
    let (_, _, handwritten) = check(&format!("{AUTHORED}\n{incomplete}"));
    for diagnostics in [generated, handwritten] {
        assert!(
            diagnostics.contains("not all trait methods are implemented"),
            "{diagnostics}"
        );
    }
}
