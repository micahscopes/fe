use common::{
    InputDb,
    diagnostics::{CompleteDiagnostic, Severity, Span, cmp_complete_diagnostics},
    file::File,
    generation::plans_for,
    ingot::Stage,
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

fn check(source: &str) -> (DriverDataBase, File, Vec<CompleteDiagnostic>) {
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
    let mut diagnostics: Vec<_> = match prepare_file(&mut db, file) {
        Ok(_) => {
            let top = db.top_mod(file);
            hir::analysis::initialize_analysis_pass()
                .run_on_module(&db, top)
                .into_iter()
                .map(|diagnostic| db.complete_diagnostic(diagnostic.as_ref(), top.stage(&db)))
                .collect()
        }
        Err(error) => GenerationError::merged_errors([&error])
            .into_iter()
            .flat_map(|error| error.complete_diagnostics(&db))
            .collect(),
    };
    diagnostics.sort_by(cmp_complete_diagnostics);
    diagnostics.dedup();
    (db, file, diagnostics)
}

fn span_source<'a>(file: File, source: &'a str, span: &Span) -> &'a str {
    assert_eq!(span.file, file);
    &source[usize::from(span.range.start())..usize::from(span.range.end())]
}

fn primary(diagnostic: &CompleteDiagnostic) -> &Span {
    diagnostic
        .sub_diagnostics
        .iter()
        .find(|label| label.is_primary())
        .and_then(|label| label.span.as_ref())
        .expect("located primary diagnostic")
}

fn assert_answer(items: &str, expression: &str) {
    let source = program(
        items,
        &format!("pub const fn answer() -> u256 {{ {expression} }}"),
    );
    let (db, file, diagnostics) = check(&source);
    assert!(
        diagnostics.is_empty(),
        "{}",
        db.format_complete_diagnostics(&diagnostics)
    );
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

fn assert_locality_error(source: &str, header: &str) {
    let (db, file, diagnostics) = check(source);
    let report = db.format_complete_diagnostics(&diagnostics);
    let locality: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.message == "implementation must belong to this request")
        .collect();
    let [error] = locality.as_slice() else {
        panic!("expected one locality error: {report}");
    };
    assert_eq!(error.error_code.to_string(), "19-0000", "{report}");
    assert!(
        error
            .sub_diagnostics
            .iter()
            .any(|label| label.message == "request declared here"
                && label
                    .span
                    .as_ref()
                    .is_some_and(|span| span_source(file, source, span) == header)),
        "{report}"
    );
    assert!(plans_for(&db, file, Stage::Prepared).is_none(), "{report}");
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
        assert_locality_error(&program(items, ""), "pub mod numbers with (Provider)");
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
    assert_locality_error(&source, "pub mod other with (Other)");
}

#[test]
fn implementation_ownership_and_selection_checks_authored_overlap() {
    let source = program(
        "pub struct S {}\nimpl Flag for S { const fn value() -> u256 { 1 } }",
        "impl Flag for numbers::S { const fn value() -> u256 { 2 } }",
    );
    let (db, file, diagnostics) = check(&source);
    let [diagnostic] = diagnostics.as_slice() else {
        panic!(
            "expected one overlap: {}",
            db.format_complete_diagnostics(&diagnostics)
        );
    };
    assert_eq!(diagnostic.message, "conflicting trait implementations");
    assert_eq!(diagnostic.error_code.to_string(), "5-0001");
    let mut implementations: Vec<_> = diagnostic
        .sub_diagnostics
        .iter()
        .filter(|label| {
            matches!(
                label.message.as_str(),
                "this trait implementation" | "conflicts with this trait implementation"
            )
        })
        .map(|label| {
            (
                label.is_primary(),
                span_source(file, &source, label.span.as_ref().unwrap()),
            )
        })
        .collect();
    implementations.sort_unstable();
    assert_eq!(implementations.len(), 2);
    assert_eq!(
        implementations
            .iter()
            .filter(|(primary, _)| *primary)
            .count(),
        1
    );
    let mut receivers: Vec<_> = implementations
        .into_iter()
        .map(|(_, receiver)| receiver)
        .collect();
    receivers.sort_unstable();
    assert_eq!(receivers, ["S", "numbers::S"]);
    let requests: Vec<_> = diagnostic
        .sub_diagnostics
        .iter()
        .filter(|label| label.message == "request declared here")
        .collect();
    let [request] = requests.as_slice() else {
        panic!("expected one generated request label: {diagnostic:?}");
    };
    assert_eq!(
        span_source(file, &source, request.span.as_ref().unwrap()),
        "pub mod numbers with (Provider)"
    );
    let quotations: Vec<_> = diagnostic
        .sub_diagnostics
        .iter()
        .filter(|label| label.message == "quotation contributed this implementation")
        .collect();
    assert_eq!(quotations.len(), 1);
    let quote = span_source(file, &source, quotations[0].span.as_ref().unwrap());
    assert!(quote.starts_with("quote {") && quote.contains("impl Flag for S"));
}

#[test]
fn implementation_ownership_and_selection_preserves_ordinary_orphans() {
    let declarations = "
pub struct S {}
impl core::ops::Add<S> for u256 {
    fn add(own self, _ other: own S) -> u256 { self }
}
";
    compare_ordinary_errors(
        &program(declarations, ""),
        declarations,
        "external trait cannot be implemented for external type",
        Some(("5-0000", declarations.trim().split_once('\n').unwrap().1)),
    );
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
        assert!(
            diagnostics.is_empty(),
            "{}",
            db.format_complete_diagnostics(&diagnostics)
        );
        assert_evaluates_to_one(&db, file);
    }

    let incomplete = "pub struct S {}\nimpl Flag for S {}";
    compare_ordinary_errors(
        &program(incomplete, ""),
        &format!("{AUTHORED}\n{incomplete}"),
        "not all trait methods are implemented",
        None,
    );
}

#[test]
fn implementation_ownership_and_selection_preserves_unsatisfied_bounds() {
    let bound = "pub trait Required {}\npub trait Bounded { const fn value() -> u256 }";
    // Force a well-formedness failure in the header while its nested receiver
    // already supplies an independent locality witness.
    let anchor =
        "pub struct S {}\nimpl Bounded for Wrap<Constrained<S>> { const fn value() -> u256 { 1 } }";
    let bounded =
        format!("{bound}\npub struct Constrained<T> where T: Required {{ pub value: T }}");
    let generated = program(anchor, &bounded);
    let handwritten = format!("{AUTHORED}\n{bounded}\n{anchor}");
    compare_ordinary_errors(
        &generated,
        &handwritten,
        "doesn't implement `Required`",
        None,
    );
}

fn compare_ordinary_errors(
    generated: &str,
    written: &str,
    expected: &str,
    exact: Option<(&str, &str)>,
) {
    let keys = |source: &str| {
        let (db, file, diagnostics) = check(source);
        let report = db.format_complete_diagnostics(&diagnostics);
        let mut keys: Vec<_> = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .map(|diagnostic| {
                let syntax = span_source(file, source, primary(diagnostic));
                let mut labels: Vec<_> = diagnostic
                    .sub_diagnostics
                    .iter()
                    .filter(|label| {
                        !matches!(
                            label.message.as_str(),
                            "request declared here"
                                | "quotation contributed this implementation"
                                | "module requested here"
                        )
                    })
                    .map(|label| {
                        (
                            label.is_primary(),
                            label.message.clone(),
                            label
                                .span
                                .as_ref()
                                .map(|span| span_source(file, source, span).to_owned()),
                        )
                    })
                    .collect();
                labels.sort_unstable();
                (
                    diagnostic.error_code.to_string(),
                    diagnostic.message.clone(),
                    syntax.to_owned(),
                    labels,
                )
            })
            .collect();
        assert!(!keys.is_empty() && report.contains(expected), "{report}");
        if let Some((code, expected_primary)) = exact {
            let [error] = keys.as_slice() else {
                panic!("expected one error: {report}")
            };
            assert_eq!(error.0, code, "{report}");
            assert_eq!(error.2, expected_primary, "{report}");
        }
        keys.sort_unstable();
        keys
    };
    assert_eq!(keys(generated), keys(written));
}
