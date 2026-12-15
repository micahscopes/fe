//! Written generation requests together with recursive type functions.

use common::{
    InputDb,
    diagnostics::Severity,
    file::File,
    ingot::Ingot,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::analysis::{
    semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
    ty::ty_check::BodyOwner,
};
use url::Url;

const SUBJECT: &str =
    include_str!("fixtures/combined_type_functions/c1_derive_subject_computed.fe");
const PROVIDER: &str = include_str!("fixtures/combined_type_functions/c2_provider_computed.fe");
const BOUND: &str = include_str!("fixtures/combined_type_functions/c3_header_bound_computed.fe");
const ARM: &str = include_str!("fixtures/combined_type_functions/c5_arm_reads_derived_type.fe");

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn load_file(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    let url = Url::parse(&format!("file:///combined-type-functions/{name}.fe")).unwrap();
    db.workspace().update(db, url, source.to_owned())
}

fn diagnostics(db: &DriverDataBase, ingot: Ingot<'_>) -> String {
    let hir = db.run_on_ingot(ingot);
    if hir.has_errors(db) {
        return hir.format_diags(db);
    }
    let semantic = db.mir_diagnostics_for_ingot(ingot);
    if semantic.iter().any(|diag| diag.severity == Severity::Error) {
        return db.format_complete_diagnostics(&semantic);
    }
    String::new()
}

/// The report of preparing and checking `source`, empty if it is accepted.
fn report(db: &mut DriverDataBase, name: &str, source: &str) -> (File, String) {
    let file = load_file(db, name, source);
    let report = match prepare_file(db, file) {
        Err(error) => error.located(db),
        Ok(_) => diagnostics(db, db.top_mod(file).ingot(db)),
    };
    (file, report)
}

fn location(source: &str, needle: &str) -> String {
    source
        .lines()
        .enumerate()
        .find_map(|(row, line)| {
            line.find(needle)
                .map(|column| format!("{}:{}", row + 1, column + 1))
        })
        .unwrap_or_else(|| panic!("missing {needle}"))
}

fn error_count(report: &str) -> usize {
    report.matches("error[").count()
}

#[test]
fn derive_request_naming_a_computed_subject_is_refused_once_per_request() {
    let mut db = new_db();
    let (_, report) = report(&mut db, "c1", SUBJECT);
    assert_eq!(error_count(&report), 2, "{report}");
    assert_eq!(report.matches("error[3-0098]").count(), 2, "{report}");
    for needle in ["Pow2<2> with", "P3 with"] {
        let expected = location(SUBJECT, needle);
        assert!(
            report.contains(&format!(":{expected}")),
            "missing a refusal at {needle}:\n{report}"
        );
    }
}

#[test]
fn derive_provider_naming_a_computed_type_is_refused_at_the_provider_clause() {
    let mut db = new_db();
    let (_, report) = report(&mut db, "c2", PROVIDER);
    assert_eq!(error_count(&report), 1, "{report}");
    assert!(
        report.contains(
            "error[19-0000]: the provider of a derive request must be written as a concrete type or an alias of one; a type computed by a type function cannot select a provider"
        ),
        "{report}"
    );
    assert!(
        report.contains(&format!(":{}", location(PROVIDER, "Pick<1>)"))),
        "{report}"
    );
}

#[test]
fn module_provider_naming_a_computed_type_is_refused_at_the_provider_clause() {
    let declarations = r#"use core::meta::{Code, Generate, Item}

pub struct Provider {}
impl Generate for Provider {
    const fn generate() -> Code<Item> {
        quote { pub const VALUE: u256 = 7 }
    }
}
recursive type fn Pick<const N: usize>() -> (*) {
    match N {
        0 => Provider
        _ => Pick<{N - 1}>
    }
}
type Choice = Pick<1>
"#;
    let mut db = new_db();
    let control = format!(
        "{declarations}pub mod made with (Provider)\npub const ANSWER: u256 = made::VALUE\n"
    );
    let (_, accepted) = report(&mut db, "module_control", &control);
    assert!(accepted.is_empty(), "{accepted}");

    for (name, provider) in [("module_direct", "Pick<1>"), ("module_alias", "Choice")] {
        let source = format!("{declarations}pub mod made with ({provider})\n");
        let (_, refusal) = report(&mut db, name, &source);
        let expected = location(&source, &format!("{provider})"));
        assert_eq!(error_count(&refusal), 1, "{refusal}");
        assert!(
            refusal.contains(
                "error[19-0000]: the provider of a module request must be written as a concrete type or an alias of one; a type computed by a type function cannot select a provider"
            ),
            "{refusal}"
        );
        assert!(refusal.contains(&format!(":{expected}")), "{refusal}");
    }
}

#[test]
fn derive_header_bound_naming_a_computed_type_is_accepted() {
    let mut db = new_db();
    let source = format!("{BOUND}\nconst fn actual() -> usize {{ three() }}\n");
    let (file, report) = report(&mut db, "c3", &source);
    assert!(report.is_empty(), "{report}");
    let module = db.top_mod(file);
    let actual = module
        .all_funcs(&db)
        .iter()
        .copied()
        .find(|func| {
            func.name(&db)
                .to_opt()
                .is_some_and(|name| name.data(&db) == "actual")
        })
        .expect("missing witness");
    let owner = BodyOwner::Func(actual, None);
    match eval_body_owner_const_with_args(
        &db,
        owner,
        GenericSubst::for_body_owner(&db, owner, Vec::new()),
        Vec::new(),
    )
    .outcome
    {
        EvalOutcome::Ready(value) => assert_eq!(value.pretty_print(&db), "0"),
        outcome => panic!("failed to evaluate: {outcome:?}"),
    }
}

#[test]
fn type_function_arm_reading_a_derived_associated_type_is_accepted() {
    let mut db = new_db();
    let (_, report) = report(&mut db, "c5", ARM);
    assert!(report.is_empty(), "{report}");
}
