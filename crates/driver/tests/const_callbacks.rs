use common::{
    InputDb,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{
    DriverDataBase,
    generation::{prepare_file, prepare_ingots},
    init_ingot,
};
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

const RUNTIME_METHOD: &str = r#"
pub struct Runtime {}
impl Fn(u256) -> _ for Runtime {
    uses E = ()
    type Out = u256
    fn call(self, _ x: u256) -> u256 { x + 1 }
}
"#;
const APPLY: &str =
    "const fn apply<F: Fn(u256) -> u256>(_ f: F, _ x: u256) -> u256 uses F::E { f(x) }";

#[test]
fn const_callback_dispatch_refuses_the_selected_runtime_method() {
    let mut db = database();
    let file = load(
        &mut db,
        &format!(
            "{RUNTIME_METHOD}\n{APPLY}\npub const fn answer() -> u256 {{ apply(Runtime {{}}, 41) }}"
        ),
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
    assert_eq!(implementation.name(&db).to_opt().unwrap().data(&db), "call");
}

#[test]
fn const_callback_generation_labels_the_selected_runtime_method() {
    let source = format!(
        "{APPLY}\n{}",
        r#"
use ingot::runtime::Runtime
use core::meta::{Code, Generate, Item}
pub struct Generator {}
impl Generate for Generator {
    const fn generate() -> Code<Item> {
        let result = apply(Runtime {}, 41)
        quote { pub const N: u256 = ${result} }
    }
}
pub mod made with (Generator)
"#
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(
        dir.path().join("fe.toml"),
        "[ingot]\nname = \"callbacks\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("src/lib.fe"), &source).unwrap();
    std::fs::write(dir.path().join("src/runtime.fe"), RUNTIME_METHOD).unwrap();
    let root = Url::from_directory_path(dir.path().canonicalize().unwrap()).unwrap();
    let mut db = database();
    assert!(!init_ingot(&mut db, &root));
    let error = prepare_ingots(&mut db, std::slice::from_ref(&root))
        .expect_err("runtime callback must prevent publication");
    let extract =
        |range: parser::TextRange| &source[usize::from(range.start())..usize::from(range.end())];
    assert_eq!(error.file, root.join("src/lib.fe").unwrap());
    assert!(
        extract(error.range()).contains("f(x)"),
        "{}",
        error.located(&db)
    );
    let (file, request) = error.related_request().expect("request label");
    assert_eq!(file, &error.file);
    assert!(extract(request).contains("with (Generator)"));
    let (file, method, _) = error
        .related()
        .iter()
        .find(|(_, _, message)| message.contains("selected implementation"))
        .expect("implementation label");
    assert_eq!(file, &root.join("src/runtime.fe").unwrap());
    assert_eq!(
        &RUNTIME_METHOD[usize::from(method.start())..usize::from(method.end())],
        "call"
    );
}

#[test]
fn const_callback_predicate_labels_the_selected_runtime_method() {
    let source = format!(
        "{RUNTIME_METHOD}\n{APPLY}\n{}",
        r#"
fn requires<const N: u256>() where { apply(Runtime {}, N) > 0 } {}
pub fn demand() { requires<41>() }
"#
    );
    let mut db = database();
    let file = load(&mut db, &source);
    let diagnostics = hir_diagnostics(&db, file);
    let requirement = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.message == "const requirement is not satisfied")
        .unwrap_or_else(|| panic!("{}", db.format_complete_diagnostics(&diagnostics)));
    assert!(
        requirement
            .sub_diagnostics
            .iter()
            .any(|label| label.message == "required by this predicate")
    );
    let implementation = requirement
        .sub_diagnostics
        .iter()
        .find(|label| label.message.contains("selected implementation"))
        .unwrap_or_else(|| panic!("{}", db.format_complete_diagnostics(&diagnostics)));
    let span = implementation.span.as_ref().unwrap();
    assert_eq!(span.file, file);
    assert_eq!(
        &source[usize::from(span.range.start())..usize::from(span.range.end())],
        "call"
    );
}

#[test]
fn const_callback_preserves_provider_and_operator_diagnostics() {
    for (source, count) in [
        (
            include_str!(
                "../../uitest/fixtures/ty_check/const_fn/trait_provider_nonconst_method.fe"
            ),
            1,
        ),
        (
            include_str!("../../uitest/fixtures/ty_check/const_fn/non_const_operator_impl.fe"),
            2,
        ),
    ] {
        let mut db = database();
        let file = load(&mut db, source);
        let diagnostics = hir_diagnostics(&db, file);
        assert_eq!(
            diagnostics
                .iter()
                .filter(|error| error.message == "non-const call in `const fn`")
                .count(),
            count,
            "{}",
            db.format_complete_diagnostics(&diagnostics)
        );
    }
}

#[test]
fn const_callback_transports_direct_and_forwarded_immutable_rows() {
    let mut db = database();
    let file = load(
        &mut db,
        r#"
trait Cfg { const fn k(ref self) -> u256 }
struct Conf { v: u256 }
impl Cfg for Conf { const fn k(ref self) -> u256 { self.v } }
struct AddCfg {}
impl Copy for AddCfg {}
impl Fn(u256) -> _ for AddCfg {
    uses E = (c: Cfg)
    type Out = u256
    const fn call(self, _ x: u256) -> u256 uses E { x + c.k() }
}
struct Forward<F> { callback: F }
impl<F: Fn(u256) -> u256> Fn(u256) -> _ for Forward<F> where F: Copy {
    uses E = F::E
    type Out = u256
    const fn call(self, _ x: u256) -> u256 uses E {
        let f = self.callback
        f(x)
    }
}
const fn apply<F: Fn(u256) -> u256>(_ f: F, _ x: u256) -> u256 uses F::E { f(x) }
pub const fn answer() -> u256 {
    with (Cfg = Conf { v: 20 }) {
        apply(AddCfg {}, 1) + apply(Forward { callback: AddCfg {} }, 1)
    }
}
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
struct Counter {}
impl Fn(u256) -> _ for Counter {
    uses E = (n: mut u256)
    type Out = u256
    fn call(self, _ x: u256) -> u256 uses E {
        n += 1
        x + n
    }
}
const fn apply<F: Fn(u256) -> u256>(_ f: F, _ x: u256) -> u256 uses F::E { f(x) }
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
