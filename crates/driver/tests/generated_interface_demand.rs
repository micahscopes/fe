//! Placement preserves when the compiler demands the value of an array length.

use common::{
    InputDb,
    diagnostics::{CompleteDiagnostic, Severity, Span},
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{
    DriverDataBase,
    generation::{GenerationError, prepare_file},
};
use hir::{
    analysis::{
        initialize_analysis_pass,
        semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
        ty::ty_check::BodyOwner,
    },
    hir_def::Func,
    lower::module_tree,
};
use url::Url;

const CONTROL: &str = include_str!("fixtures/r4_type_needs_derived_const.fe");
const C_REQUEST: &str = "pub mod c with (MakeLength)";
const D_REQUEST: &str = "pub mod d with (MakeRow)";

#[derive(Clone, Copy)]
enum Length {
    Derived,
    Recursive,
    DemandedDuringGeneration,
}

fn source(
    generated_c: bool,
    generated_d: bool,
    reverse: bool,
    length: Length,
    third_field: bool,
    three_bytes: bool,
) -> String {
    let (derive, _) = CONTROL.split_once("\npub const N: usize").unwrap();
    let derive = if third_field {
        derive.replace("pub b: u256", "pub b: u256, pub c: u256")
    } else {
        derive.to_owned()
    };
    let initializer = match (length, generated_c) {
        (Length::Recursive, _) => "N",
        (_, true) => "<Data as Arity>::arity()",
        (_, false) => "<ingot::Data as ingot::Arity>::arity()",
    };
    let length_item = format!("pub const N: usize = {initializer}");
    let (c_writer, c) = if generated_c {
        (
            provider("MakeLength", "length_items", "", &length_item),
            C_REQUEST.to_owned(),
        )
    } else {
        (String::new(), format!("pub mod c {{ {length_item} }}"))
    };
    let (d_writer, d) = if generated_d {
        let (computation, bound) = if matches!(length, Length::DemandedDuringGeneration) {
            ("let n = c::N", "${n}")
        } else {
            ("", "c::N")
        };
        let row_item = format!("pub struct Row {{ pub bytes: [u8; {bound}] }}");
        (
            provider("MakeRow", "row_items", computation, &row_item),
            D_REQUEST.to_owned(),
        )
    } else {
        (
            String::new(),
            "pub mod d { pub struct Row { pub bytes: [u8; ingot::c::N] } }".to_owned(),
        )
    };
    let (first, second) = if reverse { (d, c) } else { (c, d) };
    let array = if three_bytes { "[1, 2, 3]" } else { "[1, 2]" };
    format!(
        r#"{derive}
use core::meta::Generate
{c_writer}
{d_writer}
{first}
{second}

#[test]
const fn row_has_two() {{
    let r = d::Row {{ bytes: {array} }}
    assert!(r.bytes[1] == 2)
}}
"#
    )
}

fn provider(ty: &str, helper: &str, computation: &str, item: &str) -> String {
    format!(
        r#"
const fn {helper}() -> Code<Item> {{
    {computation}
    quote {{ {item} }}
}}

pub struct {ty} {{}}
impl Generate for {ty} {{
    const fn generate() -> Code<Item> {{ {helper}() }}
}}
"#
    )
}

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn load(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    let (_, parse_errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(
        parse_errors.is_empty(),
        "{name}: {parse_errors:?}\n{source}"
    );
    let url = Url::parse(&format!("file:///generated-interface-demand/{name}.fe")).unwrap();
    db.workspace().update(db, url, source.to_owned())
}

fn prepare(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    let file = load(db, name, source);
    let prepared = prepare_file(db, file)
        .unwrap_or_else(|failure| panic!("{name}:\n{}\n{source}", failure.located(db)));
    assert!(prepared, "{name} did not prepare its derive request");
    file
}

fn ordinary_errors(db: &DriverDataBase, file: File) -> Vec<CompleteDiagnostic> {
    let ingot = db.top_mod(file).ingot(db);
    let hir = initialize_analysis_pass()
        .run_on_module_tree(db, module_tree(db, ingot))
        .into_iter()
        .map(|diagnostic| diagnostic.to_complete(db));
    let mut errors = Vec::new();
    for diagnostic in hir.filter(|diagnostic| diagnostic.severity == Severity::Error) {
        if !errors.contains(&diagnostic) {
            errors.push(diagnostic);
        }
    }
    if errors.is_empty() {
        errors.extend(
            db.mir_diagnostics_for_ingot(ingot)
                .into_iter()
                .filter(|diagnostic| diagnostic.severity == Severity::Error),
        );
    }
    errors
}

fn only_test<'db>(db: &'db DriverDataBase, file: File) -> Func<'db> {
    let errors = ordinary_errors(db, file);
    assert!(
        errors.is_empty(),
        "{}",
        db.format_complete_diagnostics(&errors)
    );
    let tests: Vec<_> = db
        .top_mod(file)
        .all_funcs(db)
        .iter()
        .copied()
        .filter(|function| function.is_test(db))
        .collect();
    let [test] = tests.as_slice() else {
        panic!("expected exactly one Fe test, found {}", tests.len());
    };
    assert_eq!(test.name(db).to_opt().unwrap().data(db), "row_has_two");
    *test
}

fn assert_passes(db: &DriverDataBase, file: File) {
    // Run the Fe test assertion through the driver's const evaluator.
    let owner = BodyOwner::Func(only_test(db, file), None);
    match eval_body_owner_const_with_args(
        db,
        owner,
        GenericSubst::for_body_owner(db, owner, Vec::new()),
        Vec::new(),
    )
    .outcome
    {
        EvalOutcome::Ready(value) => assert_eq!(value.pretty_print(db), "()"),
        outcome => panic!("row_has_two failed: {outcome:?}"),
    }
}

fn assert_span(span: &Span, file: File, source: &str, anchor: &str, token: &str) {
    let anchor_offset = source.find(anchor).unwrap();
    let start = anchor_offset + anchor.rfind(token).unwrap();
    assert_eq!(span.file, file);
    assert_eq!(
        (
            usize::from(span.range.start()),
            usize::from(span.range.end())
        ),
        (start, start + token.len()),
    );
}

fn assert_ordinary_error(
    file: File,
    source: &str,
    error: &CompleteDiagnostic,
    cause: &str,
    cycle: bool,
    generated_c: bool,
) {
    let (code, message, anchor, token) = if cycle {
        (
            "3-0037",
            "recursive constant definition",
            "pub const N: usize = N",
            "N",
        )
    } else {
        ("8-0000", "type mismatch", "bytes: [1, 2]", "[1, 2]")
    };
    assert_eq!(error.error_code.to_string(), code);
    assert_eq!(error.message, message);
    assert!(error.notes.is_empty(), "{error:?}");
    let primary = error
        .sub_diagnostics
        .iter()
        .find(|label| label.is_primary())
        .unwrap();
    assert_eq!(primary.message, cause);
    assert_span(primary.span.as_ref().unwrap(), file, source, anchor, token);
    let secondary: Vec<_> = error
        .sub_diagnostics
        .iter()
        .filter(|label| !label.is_primary())
        .collect();
    if cycle && generated_c {
        let [request] = secondary.as_slice() else {
            panic!("expected one module request label: {error:?}");
        };
        assert_eq!(request.message, "module requested here");
        assert_span(
            request.span.as_ref().unwrap(),
            file,
            source,
            C_REQUEST,
            C_REQUEST,
        );
    } else {
        assert!(secondary.is_empty(), "{error:?}");
    }
}

#[test]
fn ordinary_and_generated_interface_demand_agree() {
    let mut control_db = new_db();
    let control = prepare(&mut control_db, "control", CONTROL);
    only_test(&control_db, control);

    for generated_c in [false, true] {
        for generated_d in [false, true] {
            for reverse in [false, true] {
                let mut db = new_db();
                let fixture = |length, third_field, three_bytes| {
                    source(
                        generated_c,
                        generated_d,
                        reverse,
                        length,
                        third_field,
                        three_bytes,
                    )
                };
                let initial = fixture(Length::Derived, false, false);
                let file = prepare(&mut db, "row", &initial);
                assert_passes(&db, file);

                let changed = fixture(Length::Derived, true, false);
                let file = prepare(&mut db, "row", &changed);
                let errors = ordinary_errors(&db, file);
                let [mismatch] = errors.as_slice() else {
                    panic!(
                        "expected one length mismatch:\n{}",
                        db.format_complete_diagnostics(&errors)
                    );
                };
                assert_ordinary_error(
                    file,
                    &changed,
                    mismatch,
                    "expected `[u8; 3]`, but `[u8; 2]` is given",
                    false,
                    generated_c,
                );

                let fixed = fixture(Length::Derived, true, true);
                let file = prepare(&mut db, "row", &fixed);
                assert_passes(&db, file);

                let cycle = fixture(Length::Recursive, false, false);
                let file = prepare(&mut db, "cycle", &cycle);
                let mut errors = ordinary_errors(&db, file);
                errors.sort_by(|left, right| left.error_code.cmp(&right.error_code));
                let [recursive, mismatch] = errors.as_slice() else {
                    panic!(
                        "expected a cycle and its use-site mismatch:\n{}",
                        db.format_complete_diagnostics(&errors)
                    );
                };
                assert_ordinary_error(
                    file,
                    &cycle,
                    recursive,
                    "this constant requires its own value",
                    true,
                    generated_c,
                );
                assert_ordinary_error(
                    file,
                    &cycle,
                    mismatch,
                    "expected `[u8; const N]`, but `[u8; 2]` is given",
                    false,
                    generated_c,
                );

                let (cycle, _) = cycle.split_once("#[test]").unwrap();
                let file = prepare(&mut db, "unused_cycle", cycle);
                let errors = ordinary_errors(&db, file);
                let [recursive] = errors.as_slice() else {
                    panic!(
                        "expected one declaration cycle:\n{}",
                        db.format_complete_diagnostics(&errors)
                    );
                };
                assert_ordinary_error(
                    file,
                    cycle,
                    recursive,
                    "this constant requires its own value",
                    true,
                    generated_c,
                );
            }
        }
    }

    for reverse in [false, true] {
        let mut db = new_db();
        let source = source(
            true,
            true,
            reverse,
            Length::DemandedDuringGeneration,
            false,
            false,
        );
        let file = load(&mut db, "pending", &source);
        let failure = prepare_file(&mut db, file).unwrap_err();
        let diagnostics: Vec<_> = GenerationError::merged_errors([&failure])
            .iter()
            .flat_map(|error| error.complete_diagnostics(&db))
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect();
        let [error] = diagnostics.as_slice() else {
            panic!(
                "expected exactly one pending read:\n{}",
                failure.located(&db)
            );
        };
        assert_eq!(error.error_code.to_string(), "19-0000");
        assert_eq!(error.message, "generation depends on pending module");
        assert_eq!(error.sub_diagnostics.len(), 3, "{error:?}");
        for (message, anchor, token) in [
            ("this read depends on generation", "let n = c::N", "N"),
            ("this module request is pending", C_REQUEST, C_REQUEST),
            ("generation requested here", D_REQUEST, D_REQUEST),
        ] {
            let label = error
                .sub_diagnostics
                .iter()
                .find(|label| label.message == message)
                .unwrap_or_else(|| panic!("missing label `{message}`: {error:?}"));
            assert_eq!(label.is_primary(), token == "N");
            assert_span(label.span.as_ref().unwrap(), file, &source, anchor, token);
        }
    }
}
