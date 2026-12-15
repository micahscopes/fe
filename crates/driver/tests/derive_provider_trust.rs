//! Unsafe trust of the code a derive request relies on.
//!
//! A request is judged at its own header, against the grants of the package
//! that wrote it. Each program is a small set of packages under
//! `tests/fixtures/derive_trust`, checked once with the grant that the
//! package needs withheld and once with it given.
//!
//! - `e1_provider_sel`: selecting the provider reads an `unsafe impl` of `uu`.
//! - `e3_provider_chain`: a provider bound whose proof is an infinite chain of
//!   implementations. It must finish, and `uu`'s `unsafe impl` is not used.
//! - `e4_provider_bound_const`: a bound of the provider's trait evaluates
//!   `u::peek()`, which `u` implements with unsafe code.
//! - `e5_target_const`: the target of the request has a constant argument
//!   that runs `u::peek()`, and the generated code freezes the target.
//! - `e6_field_owner_const`: the same target, whose field a generated body
//!   selects by splice.

use std::{path::PathBuf, sync::mpsc, time::Duration};

use common::{
    InputDb,
    diagnostics::Severity,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_ingots, init_ingot};
use url::Url;

const LIMIT: Duration = Duration::from_secs(60);

fn fixture(name: &str) -> Url {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/derive_trust")
        .join(name);
    Url::from_directory_path(dir.canonicalize().unwrap()).unwrap()
}

/// The errors of checking package `name`: the generation error when the
/// requests do not finish, else the diagnostics of the package.
fn check(name: &str) -> String {
    let url = fixture(name);
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    assert!(!init_ingot(&mut db, &url), "{name}: loading");
    if let Err(error) = prepare_ingots(&mut db, std::slice::from_ref(&url)) {
        return error.located(&db);
    }
    let ingot = db
        .workspace()
        .containing_ingot(&db, url)
        .expect("the package is in the workspace");
    let hir = db.run_on_ingot(ingot);
    if hir.has_errors(&db) {
        return hir.format_diags(&db);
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

/// `check`, with a limit: a request whose proof never ends is a failure of
/// the test, not a hang of the suite.
fn check_within_limit(name: &'static str) -> String {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let _ = sender.send(check(name));
        })
        .unwrap();
    receiver
        .recv_timeout(LIMIT)
        .unwrap_or_else(|_| panic!("{name}: no result within {LIMIT:?}"))
}

fn denials(report: &str) -> Vec<&str> {
    report
        .lines()
        .filter(|line| line.starts_with("error[16-0015]"))
        .collect()
}

#[test]
fn a_provider_selection_that_reads_an_unsafe_impl_is_denied_at_the_request() {
    let denied = check_within_limit("e1_provider_sel");
    let lines = denials(&denied);
    assert_eq!(lines.len(), 1, "{denied}");
    assert!(lines[0].contains("`uu`"), "{denied}");
    assert!(
        lines[0].ends_with("(derive requested by application `e1_provider_sel`)"),
        "{denied}"
    );
    assert!(denied.contains("src/lib.fe:4:1"), "{denied}");

    let granted = check_within_limit("e1_provider_sel_yes");
    assert_eq!(granted, "", "{granted}");
}

#[test]
fn a_provider_bound_with_an_unending_chain_of_impls_finishes_without_a_denial() {
    // `uu` is withheld in one package and given in the other; the chain never
    // selects its `unsafe impl`, so neither reports it. With every grant given
    // nothing else is wrong with the program, so it is accepted.
    let withheld = check_within_limit("e3_provider_chain");
    assert!(denials(&withheld).is_empty(), "{withheld}");
    let granted = check_within_limit("e3_provider_chain_yes");
    assert_eq!(granted, "", "{granted}");
}

#[test]
fn a_provider_bound_that_evaluates_unsafe_code_is_denied_at_the_request() {
    let denied = check_within_limit("e4_provider_bound_const");
    let lines = denials(&denied);
    assert_eq!(lines.len(), 1, "{denied}");
    assert!(lines[0].contains("`u`"), "{denied}");
    assert!(
        lines[0].ends_with("(derive requested by application `e4_provider_bound_const`)"),
        "{denied}"
    );
    assert!(denied.contains("src/lib.fe:2:1"), "{denied}");

    let granted = check_within_limit("e4_provider_bound_const_yes");
    assert_eq!(granted, "", "{granted}");
}

/// One denial naming `u` at the request, which is on line 2 of the program,
/// and no diagnostic once `u` is given.
fn assert_denied_at_request_and_granted_clean(denied: &str, name: &str, granted: &str) {
    let lines = denials(denied);
    assert_eq!(lines.len(), 1, "{denied}");
    assert!(lines[0].contains("`u`"), "{denied}");
    assert!(
        lines[0].ends_with(&format!("(derive requested by application `{name}`)")),
        "{denied}"
    );
    assert!(denied.contains("src/lib.fe:2:1"), "{denied}");
    assert_eq!(granted, "", "{granted}");
}

#[test]
fn a_target_constant_that_runs_unsafe_code_is_denied_at_the_request() {
    // The provider builds a value of the target, so the constant argument of
    // the target is computed to hand its value to the generated code.
    let denied = check_within_limit("e5_target_const");
    let granted = check_within_limit("e5_target_const_yes");
    assert_denied_at_request_and_granted_clean(&denied, "e5_target_const", &granted);
}

#[test]
fn a_field_owner_constant_that_runs_unsafe_code_is_denied_at_the_request() {
    // The provider selects a field of the target by splice, so the body that
    // holds the splice compares the field's owner with the type of `self`.
    let denied = check_within_limit("e6_field_owner_const");
    let granted = check_within_limit("e6_field_owner_const_yes");
    assert_denied_at_request_and_granted_clean(&denied, "e6_field_owner_const", &granted);
}
