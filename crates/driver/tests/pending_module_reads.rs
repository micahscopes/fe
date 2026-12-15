//! A provider's ordinary name lookup must account for opaque module contents.

use common::{
    InputDb,
    diagnostics::{CompleteDiagnostic, DiagnosticPass, GlobalErrorCode, LabelStyle},
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{
    DriverDataBase,
    generation::{GenerationError, prepare_file, prepare_ingots},
    init_ingot,
};
use hir::analysis::{
    semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
    ty::ty_check::BodyOwner,
};
use url::Url;

const PROTOCOL: &str = "use core::meta::{Code, Generate, Item}";
const MADE: &str = "pub mod made with (Source)";
const RESULT: &str = "pub mod result with (Reader)";
const BLOCKING: &str = "this module request is pending";
const REQUESTING: &str = "generation requested here";
const IMPORT: &str = "the pending name can reach this scope through this import";
const SOURCE: &str = r#"
pub struct Source {}
impl Generate for Source {
    const fn generate() -> Code<Item> {
        quote { pub const N: u256 = 6 }
    }
}
"#;
const READER: &str = r#"
pub struct Reader {}
impl Generate for Reader {
    const fn generate() -> Code<Item> {
        let n = read_input()
        quote { pub const X: u256 = ${n} }
    }
}
"#;

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn add_file(db: &mut DriverDataBase, source: &str) -> common::file::File {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    db.workspace().update(
        db,
        Url::parse("file:///pending-module-reads.fe").unwrap(),
        source.to_owned(),
    )
}

fn assert_const(db: &DriverDataBase, file: common::file::File, expected: &str) {
    let function = db
        .top_mod(file)
        .all_funcs(db)
        .iter()
        .copied()
        .find(|function| {
            function
                .name(db)
                .to_opt()
                .is_some_and(|name| name.data(db) == "consumer")
        })
        .unwrap();
    let owner = BodyOwner::Func(function, None);
    let result = eval_body_owner_const_with_args(
        db,
        owner,
        GenericSubst::for_body_owner(db, owner, Vec::new()),
        Vec::new(),
    )
    .outcome;
    match result {
        EvalOutcome::Ready(value) => assert_eq!(value.pretty_print(db), expected),
        other => panic!("could not evaluate consumer: {other:?}"),
    }
}

fn diagnostics(db: &DriverDataBase, failure: &GenerationError) -> Vec<CompleteDiagnostic> {
    GenerationError::merged_errors([failure])
        .into_iter()
        .flat_map(|error| error.complete_diagnostics(db))
        .collect()
}

fn assert_label(
    db: &DriverDataBase,
    diagnostic: &CompleteDiagnostic,
    file: File,
    anchor: &str,
    token: &str,
    message: Option<&str>,
) {
    let start = file.text(db).find(anchor).unwrap() + anchor.rfind(token).unwrap();
    let end = start + token.len();
    assert!(
        diagnostic.sub_diagnostics.iter().any(|label| {
            match message {
                Some(message) if !label.is_primary() && label.message == message => {}
                None if label.is_primary() => {}
                _ => return false,
            }
            label.span.as_ref().is_some_and(|span| {
                span.file == file
                    && usize::from(span.range.start()) == start
                    && usize::from(span.range.end()) == end
            })
        }),
        "missing label at {anchor:?} ({token:?}): {diagnostic:?}"
    );
}

fn ordinary_errors(db: &DriverDataBase, file: File) -> Vec<CompleteDiagnostic> {
    let module = db.top_mod(file);
    let mut diagnostics: Vec<_> = hir::analysis::initialize_analysis_pass()
        .run_on_module(db, module)
        .into_iter()
        .map(|diagnostic| diagnostic.to_complete(db))
        .filter(|diagnostic| diagnostic.severity == common::diagnostics::Severity::Error)
        .collect();
    diagnostics.sort_by(common::diagnostics::cmp_complete_diagnostics);
    diagnostics.dedup();
    diagnostics
}

fn assert_pending(db: &DriverDataBase, failure: &GenerationError, demanded: &[&str]) {
    let diagnostics = diagnostics(db, failure);
    assert_eq!(diagnostics.len(), demanded.len(), "{}", failure.located(db));
    for (diagnostic, demand) in diagnostics.iter().zip(demanded) {
        assert_eq!(
            diagnostic.error_code,
            GlobalErrorCode::new(DiagnosticPass::Derive, 0)
        );
        assert_eq!(diagnostic.message, "generation depends on pending module");
        let primary = diagnostic.first_span().unwrap();
        assert_eq!(
            &primary.file.text(db)
                [usize::from(primary.range.start())..usize::from(primary.range.end())],
            *demand
        );
        let headers = diagnostic.sub_diagnostics.iter().filter(|label| {
            label.style == LabelStyle::Secondary
                && label.span.as_ref().is_some_and(|span| {
                    span.file.text(db)
                        [usize::from(span.range.start())..usize::from(span.range.end())]
                        .contains(" with (")
                })
        });
        let expected = if *demand == "X" && demanded.len() == 1 {
            1
        } else {
            2
        };
        assert_eq!(headers.count(), expected, "{}", failure.located(db));
    }
}

#[test]
fn pending_reads_are_never_answers() {
    let mut db = new_db();
    for (read, helpers, anchor, demand, imports) in [
        ("made::N", "", "let n = made::N", "N", &[][..]),
        (
            "read_input()",
            "const fn read_input() -> u256 { made::N }",
            "made::N",
            "N",
            &[],
        ),
        (
            "read_input()",
            "const INPUT: u256 = made::N\nconst fn read_input() -> u256 { INPUT }",
            "made::N",
            "N",
            &[],
        ),
        (
            "read_input()",
            "use made::N as ALIAS\nconst fn read_input() -> u256 { ALIAS }",
            "{ ALIAS }",
            "ALIAS",
            &[],
        ),
        (
            "read_input()",
            "mod forward { pub use ingot::made::* }\nconst fn read_input() -> u256 { use ingot::forward::*\n N }",
            "\n N }",
            "N",
            &["pub use ingot::made::*", "use ingot::forward::*"],
        ),
        (
            "read_input()",
            "mod forward { pub use ingot::made::*\n pub use ingot::back::* }\nmod back { pub use ingot::forward::* }\nconst fn read_input() -> u256 { use ingot::back::*\n N }",
            "\n N }",
            "N",
            &[
                "pub use ingot::made::*",
                "pub use ingot::forward::*",
                "{ use ingot::back::*",
            ],
        ),
        ("result::X", "", "let n = result::X", "X", &[]),
    ] {
        let reader = READER.replace("read_input()", read);
        for (first, second) in [(MADE, RESULT), (RESULT, MADE)] {
            let source = format!(
                "{PROTOCOL}\n{SOURCE}\n{reader}\n{first}\n{second}\n{helpers}\nfn consumer() -> u256 {{ result::X }}"
            );
            let file = add_file(&mut db, &source);
            let failure = prepare_file(&mut db, file).unwrap_err();
            assert_pending(&db, &failure, &[demand]);
            let reports = diagnostics(&db, &failure);
            let report = &reports[0];
            assert_label(&db, report, file, anchor, demand, None);
            if demand == "X" {
                assert_label(&db, report, file, RESULT, RESULT, Some(BLOCKING));
            } else {
                assert_label(&db, report, file, MADE, MADE, Some(BLOCKING));
                assert_label(&db, report, file, RESULT, RESULT, Some(REQUESTING));
            }
            for import in imports {
                let token = import.strip_prefix("{ ").unwrap_or(import);
                assert_label(&db, report, file, import, token, Some(IMPORT));
            }
        }
    }
}

#[test]
fn pending_imports_respect_ordinary_precedence() {
    let mut db = new_db();
    let prefix = format!(
        "{PROTOCOL}\n{SOURCE}\n{READER}\npub mod made with (Source)\npub mod result with (Reader)\nmod authored {{ pub const N: u256 = 4 }}"
    );
    let globs = "use ingot::authored::*\nuse ingot::made::*";
    let ambiguous = format!("{prefix}\nconst fn read_input() -> u256 {{ {globs}\n N }}");
    for source in [
        ambiguous.clone(),
        ambiguous.replace("pub const N: u256 = 6", "pub const OTHER: u256 = 6"),
    ] {
        let file = add_file(&mut db, &source);
        let failure = prepare_file(&mut db, file).unwrap_err();
        assert_pending(&db, &failure, &["N"]);
        let reports = diagnostics(&db, &failure);
        let report = &reports[0];
        let import = "use ingot::made::*";
        assert_label(&db, report, file, "\n N }", "N", None);
        assert_label(&db, report, file, import, import, Some(IMPORT));
        assert_label(&db, report, file, MADE, MADE, Some(BLOCKING));
        assert_label(&db, report, file, RESULT, RESULT, Some(REQUESTING));
    }
    let consumer = "const fn consumer() -> u256 { result::X }";
    for body in [
        "use ingot::authored::N\nuse ingot::made::*\n N",
        "use ingot::authored::*\nuse ingot::made::N as OTHER\n N",
    ] {
        let file = add_file(
            &mut db,
            &format!("{prefix}\nconst fn read_input() -> u256 {{ {body} }}\n{consumer}"),
        );
        assert!(
            prepare_file(&mut db, file)
                .unwrap_or_else(|failure| panic!("{}", failure.located(&db)))
        );
        assert_const(&db, file, "4");
    }

    let reader = format!("fn consumer() -> u256 {{ {globs}\n N }}");
    let authored = "mod authored { pub const N: u256 = 4 }";
    let handwritten = format!("{authored}\npub mod made {{ pub const N: u256 = 6 }}\n{reader}");
    let generated = format!("{PROTOCOL}\n{SOURCE}\n{MADE}\n{authored}\n{reader}");
    for (source, prepared) in [(handwritten, false), (generated, true)] {
        let file = add_file(&mut db, &source);
        assert_eq!(prepare_file(&mut db, file).unwrap(), prepared);
        let reports = ordinary_errors(&db, file);
        let [report] = reports.as_slice() else {
            panic!("{}", db.format_complete_diagnostics(&reports));
        };
        assert_eq!(
            report.error_code,
            GlobalErrorCode::new(DiagnosticPass::NameResolution, 4)
        );
        assert_eq!(report.message, "`N` is ambiguous");
        assert_label(&db, report, file, "\n N }", "N", None);
    }
}

#[test]
fn pending_globs_preserve_ordinary_local_precedence() {
    let mut db = new_db();
    let source = SOURCE.replace("const N:", "const n:");
    let prefix = format!(
        "{PROTOCOL}\n{source}\n{READER}
pub mod made with (Source)
pub mod result with (Reader)
mod authored {{ pub const n: u256 = 4 }}"
    );
    let authored_prefix =
        "pub mod made { pub const n: u256 = 6 }\nmod authored { pub const n: u256 = 4 }";

    for (imports, ordinary_code, ordinary_count) in [
        (
            "use ingot::authored::*\n    use ingot::made::*",
            "2-0004",
            2,
        ),
        ("use ingot::made::*", "8-0101", 1),
    ] {
        let reader =
            format!("const fn read_input() -> u256 {{\n    {imports}\n    let n = 5\n    n\n}}");
        let handwritten = format!("{authored_prefix}\n{reader}");
        let control = add_file(&mut db, &handwritten);
        assert!(!prepare_file(&mut db, control).unwrap());
        let hir = db.run_on_ingot(db.top_mod(control).ingot(&db));
        let report = hir.format_diags(&db);
        drop(hir);
        assert_eq!(report.matches("error[").count(), ordinary_count, "{report}");
        assert_eq!(
            report.matches(&format!("error[{ordinary_code}]")).count(),
            ordinary_count,
            "{report}"
        );
        let pattern_line = handwritten
            .lines()
            .position(|line| line.trim() == "let n = 5")
            .unwrap()
            + 1;
        assert!(
            report.contains(&format!("pending-module-reads.fe:{pattern_line}:9")),
            "{report}"
        );
        if ordinary_count == 2 {
            assert!(
                report.contains(&format!("pending-module-reads.fe:{}:5", pattern_line + 1)),
                "{report}"
            );
        }

        let generated = format!("{prefix}\n{reader}\nconst fn consumer() -> u256 {{ result::X }}");
        let file = add_file(&mut db, &generated);
        let failure = prepare_file(&mut db, file).unwrap_err();
        assert_pending(&db, &failure, &["n", "n"]);
        let reports = diagnostics(&db, &failure);
        let mut reads: Vec<_> = reports
            .iter()
            .map(|report| {
                assert!(report.sub_diagnostics.iter().any(|label| {
                    label.style == LabelStyle::Secondary
                        && label.span.as_ref().is_some_and(|span| {
                            let text = span.file.text(&db);
                            &text[usize::from(span.range.start())..usize::from(span.range.end())]
                                == "use ingot::made::*"
                        })
                }));
                usize::from(report.first_span().unwrap().range.start())
            })
            .collect();
        reads.sort_unstable();
        assert_eq!(
            reads,
            [
                generated.find("let n = 5").unwrap() + "let ".len(),
                generated.find("\n    n\n}").unwrap() + "\n    ".len(),
            ]
        );
    }

    let reader = r#"
const fn read_input() -> u256 {
    let _ = {
        use ingot::authored::*
        use ingot::made::*
    }
    let n: u256 = 5
    n
}
"#;
    let control = add_file(
        &mut db,
        &format!("{authored_prefix}\n{reader}\nconst fn consumer() -> u256 {{ read_input() }}"),
    );
    assert!(!prepare_file(&mut db, control).unwrap());
    let hir = db.run_on_ingot(db.top_mod(control).ingot(&db));
    assert!(!hir.has_errors(&db), "{}", hir.format_diags(&db));
    assert_const(&db, control, "5");
    drop(hir);

    let file = add_file(
        &mut db,
        &format!("{prefix}\n{reader}\nconst fn consumer() -> u256 {{ result::X }}"),
    );
    assert!(
        prepare_file(&mut db, file).unwrap_or_else(|failure| panic!("{}", failure.located(&db)))
    );
    let hir = db.run_on_ingot(db.top_mod(file).ingot(&db));
    assert!(!hir.has_errors(&db), "{}", hir.format_diags(&db));
    assert_const(&db, file, "5");
}

#[test]
fn quoting_a_pending_reference_defers_the_read() {
    let mut db = new_db();
    let writer = r#"
pub struct Reader {}
impl Generate for Reader {
    const fn generate() -> Code<Item> {
        quote { pub const fn read() -> u256 { made::N } }
    }
}
"#;
    for headers in [
        "pub mod made with (Source)\npub mod result with (Reader)",
        "pub mod result with (Reader)\npub mod made with (Source)",
    ] {
        let source = format!(
            "{PROTOCOL}\n{SOURCE}\n{writer}\n{headers}\nconst fn consumer() -> u256 {{ result::read() }}"
        );
        let file = add_file(&mut db, &source);
        assert!(
            prepare_file(&mut db, file)
                .unwrap_or_else(|failure| panic!("{}", failure.located(&db)))
        );
        let hir = db.run_on_ingot(db.top_mod(file).ingot(&db));
        assert!(!hir.has_errors(&db), "{}", hir.format_diags(&db));
        assert_const(&db, file, "6");
    }
}

#[test]
fn pending_provider_paths_and_independent_errors_are_reported() {
    let mut db = new_db();
    let prefix = format!("{PROTOCOL}\n{SOURCE}\n{MADE}");
    let blocked = "pub mod result with (made::P)";
    let source = format!("{prefix}\n{blocked}");
    let file = add_file(&mut db, &source);
    let failure = prepare_file(&mut db, file).unwrap_err();
    assert_pending(&db, &failure, &["P"]);
    let reports = diagnostics(&db, &failure);
    assert_label(&db, &reports[0], file, blocked, "P", None);
    assert_label(&db, &reports[0], file, MADE, MADE, Some(BLOCKING));
    assert_label(&db, &reports[0], file, blocked, blocked, Some(REQUESTING));

    let authored_error = "fn wrong() -> bool { 6 }";
    let control = format!("{prefix}\n{authored_error}");
    let file = add_file(&mut db, &format!("{control}\n{blocked}"));
    let failure = prepare_file(&mut db, file).unwrap_err();
    let reports = diagnostics(&db, &failure);
    assert_eq!(reports.len(), 2, "{}", failure.located(&db));
    let pending = reports
        .iter()
        .find(|report| report.error_code == GlobalErrorCode::new(DiagnosticPass::Derive, 0))
        .unwrap();
    assert_eq!(pending.message, "generation depends on pending module");
    assert_label(&db, pending, file, blocked, "P", None);
    assert_label(&db, pending, file, MADE, MADE, Some(BLOCKING));
    assert_label(&db, pending, file, blocked, blocked, Some(REQUESTING));
    let mismatch = reports
        .iter()
        .find(|report| report.message == "type mismatch")
        .unwrap();
    assert_eq!(
        mismatch.error_code,
        GlobalErrorCode::new(DiagnosticPass::TyCheck, 0),
    );
    assert_label(&db, mismatch, file, authored_error, "6", None);

    let file = add_file(&mut db, &control);
    assert!(prepare_file(&mut db, file).unwrap());
    assert_eq!(
        ordinary_errors(&db, file).as_slice(),
        std::slice::from_ref(mismatch)
    );

    let invalid = "fn wrong() -> u256 { made::MISSING }";
    let file = add_file(&mut db, &format!("{prefix}\n{invalid}"));
    assert!(prepare_file(&mut db, file).unwrap());
    let reports = ordinary_errors(&db, file);
    let [report] = reports.as_slice() else {
        panic!("{}", db.format_complete_diagnostics(&reports));
    };
    assert_eq!(
        report.error_code,
        GlobalErrorCode::new(DiagnosticPass::NameResolution, 2)
    );
    assert_eq!(report.message, "`MISSING` is not found");
    assert_label(&db, report, file, invalid, "MISSING", None);
    assert_eq!(report.sub_diagnostics.len(), 1, "{report:?}");
    assert!(report.notes.is_empty(), "{report:?}");
}

#[test]
fn pending_mutual_reads_in_different_files() {
    for (reader_name, source_name) in [("a", "z"), ("z", "a")] {
        for (value, mutual) in [("Y", true), ("Y", false), ("N", false)] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            std::fs::create_dir(root.join("src")).unwrap();
            std::fs::write(
                root.join("fe.toml"),
                "[ingot]\nname = \"pending\"\nversion = \"0.1.0\"\n",
            )
            .unwrap();
            std::fs::write(root.join("src/lib.fe"), "").unwrap();

            let read = format!("ingot::{source_name}::made::{value}");
            let reverse_read = format!("ingot::{reader_name}::result::X");
            let reader = READER.replace("read_input()", &read);
            let provider = if mutual {
                SOURCE.replace(
                    "quote { pub const N: u256 = 6 }",
                    &format!(
                        "let n = {reverse_read}\n        quote {{ pub const {value}: u256 = ${{n}} }}"
                    ),
                )
            } else {
                SOURCE.replace("const N:", &format!("const {value}:"))
            };
            let reader_path = format!("src/{reader_name}.fe");
            let source_path = format!("src/{source_name}.fe");
            let reading =
                format!("{PROTOCOL}\n{reader}\n{RESULT}\nfn consumer() -> u256 {{ result::X }}");
            let blocking = format!("{PROTOCOL}\n{provider}\n{MADE}");
            for (path, text) in [(&reader_path, reading), (&source_path, blocking)] {
                let (_, errors) = parser::parse_source_file(&text, parser::RecoveryMode::Recover);
                assert!(errors.is_empty(), "{path}: {errors:?}\n{text}");
                std::fs::write(root.join(path), text).unwrap();
            }

            let mut db = new_db();
            let root = Url::from_directory_path(root).unwrap();
            assert!(!init_ingot(&mut db, &root));
            let failure = prepare_ingots(&mut db, std::slice::from_ref(&root)).unwrap_err();
            let reports = diagnostics(&db, &failure);
            assert_eq!(
                reports.len(),
                if mutual { 2 } else { 1 },
                "{}",
                failure.located(&db)
            );
            let reader_file = db
                .workspace()
                .get(&db, &root.join(&reader_path).unwrap())
                .unwrap();
            let source_file = db
                .workspace()
                .get(&db, &root.join(&source_path).unwrap())
                .unwrap();
            for report in &reports {
                assert_eq!(
                    report.error_code,
                    GlobalErrorCode::new(DiagnosticPass::Derive, 0)
                );
                assert_eq!(report.message, "generation depends on pending module");
                assert_eq!(report.sub_diagnostics.len(), 3, "{report:?}");
            }
            let find_report = |file| {
                let matching: Vec<_> = reports
                    .iter()
                    .filter(|report| report.first_span().unwrap().file == file)
                    .collect();
                let [report] = matching.as_slice() else {
                    panic!("expected one pending read per requesting file: {reports:?}");
                };
                *report
            };

            let reader_report = find_report(reader_file);
            assert_label(&db, reader_report, reader_file, &read, value, None);
            assert_label(
                &db,
                reader_report,
                reader_file,
                RESULT,
                RESULT,
                Some(REQUESTING),
            );
            assert_label(&db, reader_report, source_file, MADE, MADE, Some(BLOCKING));
            if mutual {
                let source_report = find_report(source_file);
                assert_label(&db, source_report, source_file, &reverse_read, "X", None);
                assert_label(
                    &db,
                    source_report,
                    source_file,
                    MADE,
                    MADE,
                    Some(REQUESTING),
                );
                assert_label(
                    &db,
                    source_report,
                    reader_file,
                    RESULT,
                    RESULT,
                    Some(BLOCKING),
                );
            }
        }
    }
}
