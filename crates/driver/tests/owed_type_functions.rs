//! Temporary refusals at the boundary between written derive and recursive type functions.
//! Run on the combined compiler.

use std::{fs, path::Path};

use common::{
    InputDb,
    diagnostics::Severity,
    file::File,
    ingot::Ingot,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{
    DriverDataBase,
    generation::{prepare_file, prepare_ingots},
    init_ingot,
};
use hir::analysis::{
    semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
    ty::ty_check::BodyOwner,
};
use tempfile::TempDir;
use url::Url;

const PROJECTION: &str = include_str!("fixtures/owed_type_functions/d_field_projection.fe");
const COMPUTED: &str = include_str!("fixtures/owed_type_functions/c4_field_computed_reflection.fe");
const PLAIN: &str = include_str!("fixtures/owed_type_functions/plain_field_reflection.fe");
const CONTRIBUTOR: &str = include_str!("fixtures/owed_type_functions/a.fe");
const CONDITION: &str = include_str!("fixtures/owed_type_functions/condition.fe");
const PAYLOAD: &str = include_str!("fixtures/owed_type_functions/payload.fe");
const ARRAY: &str = include_str!("fixtures/owed_type_functions/array.fe");
const PURE_CONDITION: &str = include_str!("fixtures/owed_type_functions/pure_condition.fe");
const PURE_PAYLOAD: &str = include_str!("fixtures/owed_type_functions/pure_payload.fe");
const SKIPPED_ARM: &str = include_str!("fixtures/owed_type_functions/skipped_arm.fe");

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn assert_parses(source: &str) {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{errors:?}\n{source}");
}

fn load_file(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    assert_parses(source);
    let url = Url::parse(&format!("file:///owed-type-functions/{name}.fe")).unwrap();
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

fn source_location(file: &str, source: &str, needle: &str) -> String {
    let (row, column) = source
        .lines()
        .enumerate()
        .find_map(|(row, line)| line.find(needle).map(|column| (row + 1, column + 1)))
        .unwrap_or_else(|| panic!("missing {needle} in {file}"));
    format!("{file}:{row}:{column}")
}

fn error_at<'a>(report: &'a str, location: &str, heading: &str) -> &'a str {
    report
        .split("\nerror[")
        .find(|block| {
            let Some((header, body)) = block.split_once('\n') else {
                return false;
            };
            header.contains(heading)
                && body
                    .lines()
                    .next()
                    .is_some_and(|line| line.ends_with(location))
        })
        .unwrap_or_else(|| panic!("expected {heading:?} at {location}:\n{report}"))
}

#[test]
fn reflection_refuses_unopened_projection_and_computed_field_types() {
    // OWED D2: normalize handles in the provider's view when the first
    // provider needs to open a projection or computed field type, by the time
    // derive is offered together with type functions on main. Both fixtures
    // must then pass inner_is_two, with inner() returning 2.
    for (name, source) in [
        ("d_field_projection", PROJECTION),
        ("c4_field_computed_reflection", COMPUTED),
    ] {
        let mut db = new_db();
        let file = load_file(&mut db, name, source);
        let error = prepare_file(&mut db, file).expect_err("structural reflection must refuse");
        let location = source_location(
            &format!("{name}.fe"),
            source,
            "field_count(field_type(field(ty, 0)))",
        );
        error_at(
            &error.located(&db),
            &location,
            "19-0000]: reflection requires a concrete `*`-kinded type",
        );
    }
}

#[test]
fn reflection_counts_fields_of_a_plain_record() {
    let mut db = new_db();
    let source = format!("{PLAIN}\nconst fn actual() -> usize {{ <Holder as Inner>::inner() }}\n");
    let file = load_file(&mut db, "plain_field_reflection", &source);
    assert!(prepare_file(&mut db, file).unwrap_or_else(|err| panic!("{}", err.located(&db))));
    let module = db.top_mod(file);
    let report = diagnostics(&db, module.ingot(&db));
    assert!(report.is_empty(), "{report}");

    let actual = module
        .all_funcs(&db)
        .iter()
        .copied()
        .find(|func| {
            func.name(&db)
                .to_opt()
                .is_some_and(|name| name.data(&db) == "actual")
        })
        .expect("missing reflection witness");
    let owner = BodyOwner::Func(actual, None);
    match eval_body_owner_const_with_args(
        &db,
        owner,
        GenericSubst::for_body_owner(&db, owner, Vec::new()),
        Vec::new(),
    )
    .outcome
    {
        EvalOutcome::Ready(value) => assert_eq!(value.pretty_print(&db), "2"),
        outcome => panic!("failed to evaluate the reflection witness: {outcome:?}"),
    }
}

fn write_ingot(root: &Path, name: &str, dependencies: &str, source: &str) -> Url {
    assert_parses(source);
    let dir = root.join(name);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("fe.toml"),
        format!("[ingot]\nname = \"{name}\"\nversion = \"0.1.0\"\n{dependencies}"),
    )
    .unwrap();
    fs::write(dir.join("src/lib.fe"), source).unwrap();
    Url::from_directory_path(dir.canonicalize().unwrap()).unwrap()
}

fn check_application(source: &str, grant: bool) -> String {
    let temp = TempDir::new().unwrap();
    write_ingot(temp.path(), "a", "", CONTRIBUTOR);
    let allow = if grant { ", allow_unsafe = true" } else { "" };
    let app = write_ingot(
        temp.path(),
        "b",
        &format!("[dependencies]\na = {{ path = \"../a\"{allow} }}\n"),
        source,
    );
    let mut db = new_db();
    assert!(!init_ingot(&mut db, &app), "ingot initialization failed");
    if let Err(error) = prepare_ingots(&mut db, std::slice::from_ref(&app)) {
        return error.located(&db);
    }
    let ingot = db
        .workspace()
        .containing_ingot(&db, app)
        .expect("application ingot must be loaded");
    diagnostics(&db, ingot)
}

#[test]
fn ordinary_array_evaluation_honors_the_grant() {
    let granted = check_application(ARRAY, true);
    assert!(granted.is_empty(), "{granted}");
    let denied = check_application(ARRAY, false);
    error_at(
        &denied,
        &source_location("src/lib.fe", ARRAY, "const X"),
        "16-0015]: body reaches unsafe code in `a`, which is not allowed to use it",
    );
}

#[test]
fn type_function_permission_evidence_is_refused_even_with_a_grant() {
    // OWED D3: permission evidence through type function unfolding. The
    // condition and the selected payload are separate fixtures, each with its
    // own contributor `a` and its own use `F<2>`.
    //
    // Today an evaluation that used unsafe code of another package is refused
    // at the written application (error 3-0102, naming `a`), whether or not the
    // package is granted, because the evidence of an unfolding is not carried to
    // its uses. After evidence propagation:
    // - the GRANTED application must compile to the same type as its pure
    //   control, so the first assertion of each phase must then be that the
    //   report is empty;
    // - the DENIED application must still fail at `F<2>` naming `a`, as the
    //   permission denial 16-0015, and not as the temporary refusal.
    for (phase, source) in [("condition", CONDITION), ("payload", PAYLOAD)] {
        let location = source_location("src/lib.fe", source, "F<2>");
        let granted = check_application(source, true);
        let refusal = error_at(
            &granted,
            &location,
            "3-0102]: not yet supported: a type function relies on unsafe code of another package",
        );
        assert!(
            refusal.contains("used unsafe code of `a`") && !refusal.contains("16-0015"),
            "expected the temporary {phase} evidence refusal naming `a` for the granted application:\n{granted}"
        );

        let denied = check_application(source, false);
        let denial = error_at(&denied, &location, "]: ");
        assert!(
            denial.contains("`a`"),
            "expected a refusal naming `a` for the ungranted {phase}:\n{denied}"
        );
        assert!(
            denial.lines().next().unwrap().starts_with("3-0102]")
                || denial.lines().next().unwrap().starts_with("16-0015]"),
            "expected the temporary refusal or the permission denial for the ungranted {phase}:\n{denied}"
        );
    }
}

#[test]
fn type_function_arm_that_is_not_selected_contributes_no_evidence() {
    // The arm that calls into `a` is not taken for `F<0>`, so nothing is
    // relied on and the application is accepted with and without the grant.
    for grant in [false, true] {
        let report = check_application(SKIPPED_ARM, grant);
        assert!(report.is_empty(), "grant {grant}: {report}");
    }
}

#[test]
fn pure_type_function_conditions_and_payloads_are_accepted() {
    for source in [PURE_CONDITION, PURE_PAYLOAD] {
        let report = check_application(source, false);
        assert!(report.is_empty(), "{report}\n{source}");
    }
}
