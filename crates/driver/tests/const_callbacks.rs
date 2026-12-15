use common::{
    InputDb,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::analysis::{
    semantic::{
        CtfeError, EvalFailure, EvalOutcome, GenericSubst, SemConstId, SemanticDiagnosticKind,
        eval_body_owner_const_with_args,
    },
    ty::ty_check::BodyOwner,
};
use url::Url;

fn database() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn load(db: &mut DriverDataBase, source: &str) -> File {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    db.workspace().update(
        db,
        Url::parse("file:///const-callbacks/lib.fe").unwrap(),
        source.into(),
    )
}

fn evaluate<'db>(
    db: &'db DriverDataBase,
    file: File,
    name: &str,
) -> EvalOutcome<'db, SemConstId<'db>> {
    let function = db
        .top_mod(file)
        .all_funcs(db)
        .iter()
        .copied()
        .find(|func| {
            func.name(db)
                .to_opt()
                .is_some_and(|ident| ident.data(db) == name)
        })
        .unwrap_or_else(|| panic!("missing function {name}"));
    let owner = BodyOwner::Func(function, None);
    eval_body_owner_const_with_args(
        db,
        owner,
        GenericSubst::for_body_owner(db, owner, Vec::new()),
        Vec::new(),
    )
    .outcome
}

fn assert_value(db: &DriverDataBase, file: File, expected: &str) {
    match evaluate(db, file, "answer") {
        EvalOutcome::Ready(value) => assert_eq!(value.pretty_print(db), expected),
        outcome => panic!("unexpected evaluation outcome {outcome:?}"),
    }
}

fn hir_diagnostics(
    db: &DriverDataBase,
    file: File,
) -> Vec<common::diagnostics::CompleteDiagnostic> {
    let ingot = db.top_mod(file).ingot(db);
    hir::analysis::initialize_analysis_pass()
        .run_on_module_tree(db, hir::lower::module_tree(db, ingot))
        .into_iter()
        .map(|diagnostic| diagnostic.to_complete(db))
        .filter(|diagnostic| diagnostic.severity == common::diagnostics::Severity::Error)
        .collect()
}

#[test]
fn const_callback_through_an_explicit_effect_row_returns_42() {
    let mut db = database();
    let file = load(
        &mut db,
        r#"
pub const fn apply<F: Fn(u256) -> u256>(_ f: F, _ x: u256) -> u256 uses F::E {
    f(x)
}
pub const fn answer() -> u256 { apply(|x| x + 1, 41) }
"#,
    );
    let diagnostics = hir_diagnostics(&db, file);
    assert!(
        diagnostics.is_empty(),
        "{}",
        db.format_complete_diagnostics(&diagnostics)
    );
    assert_value(&db, file, "42");
}

#[test]
fn captured_const_callback_returns_generated_item_code_on_warm_reuse() {
    let mut db = database();
    let source = r#"
use core::meta::{Code, Generate, Item}
pub struct Arithmetic {}
const fn apply<F: Fn(u256) -> Code<Item>>(_ f: F, _ x: u256) -> Code<Item> uses F::E {
    f(x)
}
impl Generate for Arithmetic {
    const fn generate() -> Code<Item> {
        let offset: u256 = 39
        let item = apply(|x| {
            let value = x + offset
            quote { pub const RESULT: u256 = ${value} }
        }, 3)
        quote { ${item} }
    }
}
pub mod numbers with (Arithmetic)
pub const fn answer() -> u256 { numbers::RESULT }
"#;
    let file = load(&mut db, source);
    assert!(prepare_file(&mut db, file).unwrap_or_else(|error| panic!("{}", error.located(&db))));
    assert_value(&db, file, "42");

    let edited = source.replace("numbers::RESULT }", "numbers::RESULT + 1 }");
    assert_eq!(file, load(&mut db, &edited));
    prepare_file(&mut db, file).unwrap_or_else(|error| panic!("{}", error.located(&db)));
    let diagnostics = hir_diagnostics(&db, file);
    assert!(
        diagnostics.is_empty(),
        "{}",
        db.format_complete_diagnostics(&diagnostics)
    );
    assert_value(&db, file, "43");
}

#[test]
fn const_callback_body_still_rejects_direct_non_const_calls() {
    let mut db = database();
    let file = load(
        &mut db,
        r#"
fn ordinary(_ x: u256) -> u256 { x }
pub const fn answer() -> u256 {
    let f = |x: u256| ordinary(x)
    f(42)
}
"#,
    );
    let diagnostics = hir_diagnostics(&db, file);
    assert!(
        diagnostics
            .iter()
            .any(|error| error.message.contains("non-const call")),
        "{}",
        db.format_complete_diagnostics(&diagnostics)
    );
}

#[test]
fn const_callback_dispatch_refuses_the_selected_runtime_method() {
    let mut db = database();
    let file = load(
        &mut db,
        r#"
trait Step {
    fn step(self, _ x: u256) -> u256
}
struct Runtime {}
impl Step for Runtime {
    fn step(self, _ x: u256) -> u256 { x + 1 }
}
const fn apply<F: Step>(_ f: F, _ x: u256) -> u256 { f.step(x) }
pub const fn answer() -> u256 { apply(Runtime {}, 41) }
"#,
    );
    let diagnostics = hir_diagnostics(&db, file);
    assert!(
        diagnostics.is_empty(),
        "{}",
        db.format_complete_diagnostics(&diagnostics)
    );
    let error = root_ctfe_error(evaluate(&db, file, "answer"));
    let CtfeError::NonConstCall {
        implementation: Some(implementation),
        ..
    } = error
    else {
        panic!("expected the selected runtime implementation, got {error:?}");
    };
    assert!(implementation.containing_impl_trait(&db).is_some());
    assert_eq!(implementation.name(&db).to_opt().unwrap().data(&db), "step");
}

fn root_ctfe_error<'db>(outcome: EvalOutcome<'db, SemConstId<'db>>) -> CtfeError<'db> {
    let EvalOutcome::Failed(EvalFailure::Ctfe(mut error)) = outcome else {
        panic!("expected a CTFE refusal, got {outcome:?}");
    };
    while let CtfeError::CalleeError { source, .. } = error {
        error = *source;
    }
    error
}

#[test]
fn const_callback_rejects_a_mutable_effect_row_component() {
    let mut db = database();
    let file = load(
        &mut db,
        r#"
trait Step {
    uses E
    fn step(self, _ x: u256) -> u256 uses E
}
struct Counter {}
impl Step for Counter {
    uses E = (n: mut u256)
    fn step(self, _ x: u256) -> u256 uses E {
        n += 1
        x + n
    }
}
const fn apply<F: Step>(_ f: F, _ x: u256) -> u256 uses F::E { f.step(x) }
pub const fn answer() -> u256 {
    var n: u256 = 0
    with (n) {
        apply(Counter {}, 41)
    }
}
"#,
    );
    let diagnostics = hir_diagnostics(&db, file);
    assert!(
        diagnostics
            .iter()
            .any(|error| { error.message == "unsupported effectful call in `const fn`" }),
        "{}",
        db.format_complete_diagnostics(&diagnostics)
    );
}

#[test]
fn const_callback_cannot_drop_a_value_with_a_destructor() {
    let mut db = database();
    let file = load(
        &mut db,
        r#"
use core::ops::Drop

struct Token { id: u256 }
impl Drop for Token {
    fn drop(own self) {}
}
const fn make(_ id: u256) -> Token { Token { id } }
pub const fn answer() -> u256 {
    let f = |token: own Token| 42
    f(make(1))
}
"#,
    );
    let error = root_ctfe_error(evaluate(&db, file, "answer"));
    let CtfeError::BodyCheckFailed { diagnostic, .. } = error else {
        panic!("expected a semantic destructor refusal, got {error:?}");
    };
    assert_eq!(
        diagnostic.diag(&db).kind,
        SemanticDiagnosticKind::ConstDestructor
    );
}
