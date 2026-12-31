use fe_hir::analysis::initialize_analysis_pass;
use fe_hir::analysis::semantic::SemanticAccessAnalysisPass;
use fe_hir::test_db::{HirAnalysisTestDb, format_diagnostics};

fn check_source(source: &str) -> String {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("owned_callable.fe".into(), source);
    let (top_mod, _) = db.top_mod(file);
    let mut pass_manager = initialize_analysis_pass();
    pass_manager.add_module_pass("SemanticAccess", Box::new(SemanticAccessAnalysisPass));
    let diags = pass_manager.run_on_module(&db, top_mod);
    format_diagnostics(&db, &diags)
}

#[test]
fn owned_and_reusable_callbacks_keep_parameter_modes() {
    let diags = check_source(
        r#"
use core::functional::{Fn, FnMut}

fn once<F: ?Droppable + FnOnce(u256) -> u256>(_ f: own F, _ input: u256) -> u256 uses F::E {
    f(input)
}

fn twice<F: ?Droppable + Fn(u256) -> u256>(_ f: F, _ input: u256) -> u256 uses F::E {
    f(input) + f(input)
}

fn twice_mut<F: ?Droppable + FnMut(u256) -> u256>(_ f: mut F, _ input: u256) -> u256 uses F::E {
    f(input) + f(input)
}

fn identity(_ input: u256) -> u256 { input }

pub fn callback_modes(_ input: u256) -> u256 {
    let constant = 7
    var f = |value: u256| value + constant
    twice(f, input) + twice_mut(mut f, input) + once(f, input) + once(identity, input)
}

pub fn generic_capture<T: ?Droppable>(_ payload: own T) -> T {
    let f = || payload
    f()
}
"#,
    );
    assert!(diags.is_empty(), "expected no diagnostics, got:\n{diags}");
}

#[test]
fn a_once_only_callback_cannot_be_copied() {
    let diags = check_source(
        r#"
pub carry struct Ticket { id: u256 }

fn settle(_ ticket: own Ticket) -> u256 {
    let Ticket { id } = ticket
    id
}

fn require_copy<F: Copy>(_ f: F) {}

pub fn try_copy(_ ticket: own Ticket) -> u256 {
    let f = || settle(ticket)
    require_copy(f)
    f()
}
"#,
    );
    assert!(
        diags.contains("trait bound") && diags.contains("Copy"),
        "expected unsatisfied Copy bound, got:\n{diags}"
    );
}

#[test]
fn an_owned_callback_must_be_accounted_for_when_skipped() {
    let diags = check_source(
        r#"
pub fn maybe_call<F: ?Droppable + FnOnce() -> u256>(_ f: own F, _ run: bool) -> u256 uses F::E {
    if run {
        f()
    } else {
        0
    }
}
"#,
    );
    assert!(
        diags.contains("error[16-0020]")
            && diags.contains("value of type `F` may be unconsumed on some paths"),
        "expected an ownership diagnostic for the skipped callback, got:\n{diags}"
    );
}
