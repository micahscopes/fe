//! A provider's ordinary name lookup must account for opaque module contents.

use common::{
    InputDb,
    diagnostics::{CompleteDiagnostic, DiagnosticPass, GlobalErrorCode, LabelStyle},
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
    for (helpers, demands) in [
        ("const fn read_input() -> u256 { made::N }", &["N"][..]),
        (
            "const INPUT: u256 = made::N\nconst fn read_input() -> u256 { INPUT }",
            &["N"],
        ),
        (
            "use made::N as ALIAS\nconst fn read_input() -> u256 { ALIAS }",
            &["ALIAS"],
        ),
        (
            "mod forward { pub use ingot::made::* }\nconst fn read_input() -> u256 { use ingot::forward::*\n N }",
            &["N"],
        ),
        (
            "mod forward { pub use ingot::made::*\n pub use ingot::back::* }\nmod back { pub use ingot::forward::* }\nconst fn read_input() -> u256 { use ingot::back::*\n N }",
            &["N"],
        ),
        ("const fn read_input() -> u256 { result::X }", &["X"]),
    ] {
        for headers in [
            "pub mod made with (Source)\npub mod result with (Reader)",
            "pub mod result with (Reader)\npub mod made with (Source)",
        ] {
            let source = format!(
                "{PROTOCOL}\n{SOURCE}\n{READER}\n{headers}\n{helpers}\nfn consumer() -> u256 {{ result::X }}"
            );
            let file = add_file(&mut db, &source);
            let failure = prepare_file(&mut db, file).unwrap_err();
            assert_pending(&db, &failure, demands);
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
        assert!(reports[0].sub_diagnostics.iter().any(|label| {
            label.style == LabelStyle::Secondary
                && label.span.as_ref().is_some_and(|span| {
                    span.file.text(&db)
                        [usize::from(span.range.start())..usize::from(span.range.end())]
                        .contains("use ingot::made::*")
                })
        }));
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
}

// The current ordinary resolver treats a same-block glob name as a pattern
// candidate. Acceptance requires the declaration and its read to use the local.
#[test]
fn pending_local_binding_shadows_globs() {
    let mut db = new_db();
    let source = SOURCE.replace("const N:", "const n:");
    let file = add_file(
        &mut db,
        &format!(
            "{PROTOCOL}\n{source}\n{READER}
pub mod made with (Source)
pub mod result with (Reader)
mod authored {{ pub const n: u256 = 4 }}
const fn read_input() -> u256 {{
    use ingot::authored::*
    use ingot::made::*
    let n = 5
    n
}}
const fn consumer() -> u256 {{ result::X }}"
        ),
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
    let source =
        format!("{PROTOCOL}\n{SOURCE}\npub mod made with (Source)\npub mod result with (made::P)");
    let file = add_file(&mut db, &source);
    let failure = prepare_file(&mut db, file).unwrap_err();
    assert_pending(&db, &failure, &["P"]);

    let authored_error = "fn wrong() -> bool { 6 }";
    let file = add_file(&mut db, &format!("{source}\n{authored_error}"));
    let failure = prepare_file(&mut db, file).unwrap_err();
    let reports = diagnostics(&db, &failure);
    assert_eq!(reports.len(), 2, "{}", failure.located(&db));
    assert!(
        reports
            .iter()
            .any(|report| report.message.contains("type mismatch"))
    );

    let file = add_file(
        &mut db,
        &format!("{PROTOCOL}\n{SOURCE}\npub mod made with (Source)\n{authored_error}"),
    );
    assert!(prepare_file(&mut db, file).unwrap());
    let hir = db.run_on_ingot(db.top_mod(file).ingot(&db));
    assert!(hir.has_errors(&db));
    assert!(hir.format_diags(&db).contains("type mismatch"));
}

#[test]
fn pending_mutual_reads_in_different_files() {
    for swap in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("src")).unwrap();
        std::fs::write(
            root.join("fe.toml"),
            "[ingot]\nname = \"pending\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(root.join("src/lib.fe"), "").unwrap();
        let names = if swap { ["z", "a"] } else { ["a", "z"] };
        for (this, other, declared, demanded) in [
            (names[0], names[1], "X", "Y"),
            (names[1], names[0], "Y", "X"),
        ] {
            let source = format!(
                r#"
{PROTOCOL}
pub struct Provider {{}}
impl Generate for Provider {{
    const fn generate() -> Code<Item> {{
        let n = ingot::{other}::made::{demanded}
        quote {{ pub const {declared}: u256 = ${{n}} }}
    }}
}}
pub mod made with (Provider)
"#
            );
            std::fs::write(root.join(format!("src/{this}.fe")), source).unwrap();
        }
        let mut db = new_db();
        let root = Url::from_directory_path(root).unwrap();
        assert!(!init_ingot(&mut db, &root));
        let failure = prepare_ingots(&mut db, &[root]).unwrap_err();
        let reports = diagnostics(&db, &failure);
        let mut demands = reports
            .iter()
            .map(|report| {
                let span = report.first_span().unwrap();
                span.file.text(&db)[usize::from(span.range.start())..usize::from(span.range.end())]
                    .to_owned()
            })
            .collect::<Vec<_>>();
        let by_request = demands.clone();
        demands.sort();
        assert_eq!(demands, ["X", "Y"], "{}", failure.located(&db));
        assert_pending(
            &db,
            &failure,
            &by_request.iter().map(String::as_str).collect::<Vec<_>>(),
        );
    }
}
