//! A type quotation (`quote type { .. }`) written in a generic helper that names
//! one of the helper's own type parameters. The programs are in
//! `fixtures/quote_helper_param/`. This file states what the substitution
//! alternative does with them: the parameter stands for the type argument the
//! helper is instantiated with, a name that is not the helper's parameter
//! resolves where the quotation was written, and a parameter of a kind the
//! fragment cannot have is refused once at the quotation.

use common::{
    InputDb,
    diagnostics::Severity,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use url::Url;

const H01: &str = include_str!("fixtures/quote_helper_param/h01_unused_helper_param.fe");
const H02: &str = include_str!("fixtures/quote_helper_param/h02_two_requests.fe");
const C01: &str = include_str!("fixtures/quote_helper_param/c01_concrete_u8_and_u16.fe");
const C02: &str = include_str!("fixtures/quote_helper_param/c02_lexical_shadowing.fe");
const C03: &str = include_str!("fixtures/quote_helper_param/c03_nested_types.fe");
const C04: &str =
    include_str!("fixtures/quote_helper_param/c04_destination_param_is_not_captured.fe");
const C05: &str = include_str!("fixtures/quote_helper_param/c05_item_quote_names_helper_param.fe");
const C06: &str = include_str!("fixtures/quote_helper_param/c06_two_distinct_helpers_one_name.fe");
const C07: &str = include_str!("fixtures/quote_helper_param/c07_provider_header_param.fe");
const C08: &str =
    include_str!("fixtures/quote_helper_param/c08_destination_header_param_is_not_captured.fe");
const K01: &str = include_str!("fixtures/quote_helper_param/k01_wrong_declared_kind_unused.fe");
const K02: &str =
    include_str!("fixtures/quote_helper_param/k02_wrong_declared_kind_two_requests.fe");
const S01: &str = include_str!("fixtures/quote_helper_param/s01_param_inside_a_spread.fe");
const S02: &str =
    include_str!("fixtures/quote_helper_param/s02_param_beside_a_spread_in_arguments.fe");

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn load(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "`{name}` must parse cleanly: {errors:?}");
    let url = Url::parse(&format!("file:///quote-helper-param/{name}.fe")).unwrap();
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

/// `Ok` when preparing the derive requests and checking report nothing, else
/// the report.
fn outcome(name: &str, source: &str) -> Result<(), String> {
    let mut db = new_db();
    let file = load(&mut db, name, source);
    if let Err(err) = prepare_file(&mut db, file) {
        return Err(err.located(&db));
    }
    let report = diagnostics(&db, file);
    if report.is_empty() {
        Ok(())
    } else {
        Err(report)
    }
}

fn errors(report: &str) -> usize {
    report.matches("error[").count()
}

fn accepted(name: &str, source: &str) {
    if let Err(report) = outcome(name, source) {
        panic!("`{name}` must be accepted:\n{report}");
    }
}

#[test]
fn an_instantiation_gives_the_quoted_type_its_argument() {
    // `mk<u8>()` is `u8` and `mk<u16>()` is `u16`: the twins type-check as the
    // arguments, and each is wrong if the other argument is written instead.
    accepted("c01", C01);
    for (from, to) in [
        (
            "twin8(_ x: <R8 as Shape>::S) -> u8",
            "twin8(_ x: <R8 as Shape>::S) -> u16",
        ),
        (
            "twin16(_ x: <R16 as Shape>::S) -> u16",
            "twin16(_ x: <R16 as Shape>::S) -> u8",
        ),
        (
            "twin8b(_ x: <R8b as Shape>::S) -> u8",
            "twin8b(_ x: <R8b as Shape>::S) -> u16",
        ),
    ] {
        assert!(C01.contains(from), "{from}");
        let report = outcome("c01_wrong", &C01.replace(from, to)).expect_err("must be refused");
        assert_eq!(errors(&report), 1, "{report}");
        assert!(report.contains("error[8-0000]"), "{report}");
    }
}

#[test]
fn a_helper_used_by_two_requests_and_an_unused_helper_are_accepted() {
    accepted("h01", H01);
    let twins = format!(
        "{H02}\nconst fn twin1(_ x: <R1 as Shape>::S) -> u8 {{ x }}\nconst fn twin2(_ x: <R2 as Shape>::S) -> u8 {{ x }}\n"
    );
    accepted("h02", &twins);
    let wrong = twins.replace(
        "twin2(_ x: <R2 as Shape>::S) -> u8",
        "twin2(_ x: <R2 as Shape>::S) -> u16",
    );
    let report = outcome("h02_wrong", &wrong).expect_err("must be refused");
    assert_eq!(errors(&report), 1, "{report}");
}

#[test]
fn the_same_helper_instantiated_twice_gives_distinct_fragments() {
    // `first<u32>()` and `second<bool>()` come from two helpers that both name `T`.
    accepted("c06", C06);
    accepted("c01", C01);
}

#[test]
fn the_helpers_parameter_shadows_a_module_type_of_the_same_name() {
    // `mk<u8>()` is `u8` although the module has `type T = u16`; `plain()` has no
    // parameter and still names the module's `T`.
    accepted("c02", C02);
    let wrong = C02.replace("-> (u8, u16) { x }", "-> (u16, u16) { x }");
    let report = outcome("c02_wrong", &wrong).expect_err("must be refused");
    assert!(report.contains("error[8-0000]"), "{report}");
}

#[test]
fn a_parameter_is_substituted_in_nested_types_and_through_nested_helpers() {
    accepted("c03", C03);
}

#[test]
fn a_helpers_parameter_is_substituted_inside_a_list_and_a_spread() {
    accepted("s01", S01);
    let wrong = S01.replace("-> (u16, u8, bool) { x }", "-> (u8, u16, bool) { x }");
    let report = outcome("s01_wrong", &wrong).expect_err("must be refused");
    assert!(report.contains("error[8-0000]"), "{report}");
}

#[test]
fn a_helpers_parameter_written_beside_a_list_splice_in_generic_arguments_is_substituted() {
    // `lead<T>` writes `Pair2<T, ${..ts}>`: a written argument before the splice is
    // the helper's own parameter. Each instantiation gives its own argument and the
    // list gives the rest, as the handwritten `Pair2<u8, bool>` and `Pair2<u16, bool>`
    // are. The twins are wrong if either instantiation is given the other's argument.
    accepted("s02", S02);
    for (from, to) in [
        (
            "twin8(_ x: own <R8 as Shape>::S) -> Pair2<u8, bool>",
            "twin8(_ x: own <R8 as Shape>::S) -> Pair2<u16, bool>",
        ),
        (
            "twin16(_ x: own <R16 as Shape>::S) -> Pair2<u16, bool>",
            "twin16(_ x: own <R16 as Shape>::S) -> Pair2<u8, bool>",
        ),
    ] {
        assert!(S02.contains(from), "{from}");
        let report = outcome("s02_wrong", &S02.replace(from, to)).expect_err("must be refused");
        assert_eq!(errors(&report), 1, "{report}");
        assert!(report.contains("error[8-0000]"), "{report}");
    }
}

#[test]
fn the_destination_and_the_provider_do_not_supply_the_helpers_parameter() {
    // The destination's own `T` is not the helper's: `S` is `u8`, not `bool`.
    accepted("c08", C08);
    // A provider generic over `P`, requested with `W<u8>`, passes `u8`.
    accepted("c07", C07);
    // A name that is not a parameter of the helper stays where it was.
    let report = outcome("c04", C04).expect_err("c04 must be refused");
    assert_eq!(errors(&report), 1, "{report}");
    assert!(report.contains("error[2-0002]"), "{report}");
}

#[test]
fn a_parameter_of_the_wrong_kind_is_refused_once_at_the_quotation() {
    // `anchor` is the line and column of `F` in `quote type { F }`: the error is
    // located at the quotation, not at a request that uses it.
    for (name, source, anchor) in [("k01", K01, ":3:18"), ("k02", K02, ":5:18")] {
        let report = outcome(name, source).expect_err("must be refused");
        assert_eq!(errors(&report), 1, "{name}: {report}");
        assert!(report.contains("error[3-0001]"), "{name}: {report}");
        assert!(
            report.contains("expected `*` kind, but `F` has `(* -> *)` kind"),
            "{name}: {report}"
        );
        assert!(report.contains(anchor), "{name}: {report}");
        assert!(report.contains("quote type { F }"), "{name}: {report}");
    }
}

#[test]
fn an_item_quotation_in_a_generic_helper_is_unchanged() {
    let report = outcome("c05", C05).expect_err("c05 must be refused at the destination");
    assert_eq!(errors(&report), 1, "{report}");
    assert!(report.contains("error[2-0002]"), "{report}");
}
