use std::{fs, path::Path};

use common::{
    InputDb,
    diagnostics::{CompleteDiagnostic, DiagnosticPass, GlobalErrorCode, Severity, Span},
    file::File,
    ingot::Stage,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{
    DriverDataBase,
    generation::{GenerationError, prepare_file, prepare_ingots},
    init_ingot,
};
use hir::{
    analysis::{
        semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
        ty::ty_check::BodyOwner,
    },
    semantic::{SymbolView, reference::Target},
};
use url::Url;

const REQUEST: &str = "pub mod numbers with (Provider)";
const SECOND: &str = "pub mod more with (Provider)";
const PROVIDER_PREFIX: &str = r#"use core::meta::{Code, Generate, Item, ident_of}
pub struct Provider {}
impl Generate for Provider {
    const fn generate() -> Code<Item> {
"#;

fn provider(body: &str) -> String {
    format!("{PROVIDER_PREFIX}{body}\n    }}\n}}\n")
}

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn manifest(directory: &Path, name: &str, dependencies: &str) {
    fs::write(
        directory.join("fe.toml"),
        format!(
            "[ingot]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[dependencies]\n{dependencies}"
        ),
    )
    .unwrap();
}

fn package(root: &Path, name: &str, dependencies: &str, source: &str) -> Url {
    let dir = root.join(name);
    fs::create_dir_all(dir.join("src")).unwrap();
    manifest(&dir, name, dependencies);
    fs::write(dir.join("src/lib.fe"), source).unwrap();
    Url::from_directory_path(dir.canonicalize().unwrap()).unwrap()
}

fn package_file(db: &DriverDataBase, url: &Url) -> File {
    db.workspace()
        .get(db, &url.join("src/lib.fe").unwrap())
        .unwrap()
}

fn load(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    let errors = parser::parse_source_file(source, parser::RecoveryMode::Recover).1;
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    db.workspace().update(
        db,
        Url::parse(&format!("file:///generated-module-evidence/{name}.fe")).unwrap(),
        source.into(),
    )
}

fn answer(db: &DriverDataBase, file: File) -> String {
    let function = db
        .top_mod(file)
        .all_funcs(db)
        .iter()
        .copied()
        .find(|function| {
            function
                .name(db)
                .to_opt()
                .is_some_and(|name| name.data(db) == "answer")
        })
        .unwrap();
    let owner = BodyOwner::Func(function, None);
    let result = eval_body_owner_const_with_args(
        db,
        owner,
        GenericSubst::for_body_owner(db, owner, Vec::new()),
        Vec::new(),
    );
    match result.outcome {
        EvalOutcome::Ready(value) => value.pretty_print(db),
        other => panic!("unexpected answer: {other:?}"),
    }
}

fn access_code() -> GlobalErrorCode {
    GlobalErrorCode::new(DiagnosticPass::SemanticAccess, 15)
}

fn syntax(source: &str, range: parser::TextRange) -> &str {
    &source[usize::from(range.start())..usize::from(range.end())]
}

#[test]
fn evidence_and_edits_follow_each_request() {
    let condition = r#"if READ == 7 {
        quote { pub const N: u256 = 7 }
    } else {
        quote { pub const N: u256 = 9 }
    }"#;
    let computed_name = r#"let name = if READ == 7 { ident_of([78]) } else { ident_of([77]) }
    quote { pub const ${name}: u256 = 7 }"#;

    for read in ["leaf::through()", "leaf::VALUE"] {
        for template in [condition, computed_name] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            let leaf_grant = "leaf = { path = \"../leaf\", allow_unsafe = true }\n";
            package(
                root,
                "leaf",
                "",
                r#"unsafe const fn raw() -> u256 { 7 }
pub const fn through() -> u256 { unsafe { raw() } }
pub const VALUE: u256 = through()
"#,
            );
            let shared_source = format!("{}{REQUEST}\n", provider(&template.replace("READ", read)));
            let shared = package(root, "shared", leaf_grant, &shared_source);
            let app = "pub const fn answer() -> u256 { shared::numbers::N }\n";
            let a = package(
                root,
                "application_a",
                "shared = { path = \"../shared\", allow_unsafe = true }\n",
                app,
            );
            let b = package(
                root,
                "application_b",
                "shared = { path = \"../shared\" }\n",
                app,
            );
            let unrelated = package(
                root,
                "unrelated",
                "leaf = { path = \"../leaf\" }\n",
                "pub const fn answer() -> u256 { 3 }\n",
            );

            let mut db = new_db();
            assert!(!init_ingot(&mut db, &a));
            let check = |db: &mut DriverDataBase, roots: &[Url], allowed: bool| {
                let result = prepare_ingots(db, roots);
                let shared_file = package_file(db, &shared);
                let plans = common::generation::plans_for(db, shared_file, Stage::Prepared);
                if allowed {
                    assert!(result.unwrap_or_else(|error| panic!("{}", error.located(db))));
                    assert!(plans.is_some(), "{read}: no generated module");
                    let file = package_file(db, &a);
                    let diagnostics = diagnostics(db, file);
                    assert!(diagnostics.is_empty(), "{read}: {diagnostics}");
                    assert_eq!(answer(db, file), "7", "{read}");
                    String::new()
                } else {
                    let error = result.expect_err("application_b lacks the grant");
                    let report = error.located(db);
                    let denials: Vec<_> = error
                        .individual_errors()
                        .filter(|error| {
                            error
                                .authored_diagnostic()
                                .is_some_and(|diag| diag.error_code == access_code())
                        })
                        .collect();
                    assert_eq!(denials.len(), 1, "{read}: {report}");
                    let denial = denials[0];
                    assert_eq!(denial.file, shared.join("src/lib.fe").unwrap(), "{report}");
                    assert_eq!(syntax(&shared_source, denial.range()), REQUEST, "{report}");
                    let diagnostic = denial.authored_diagnostic().unwrap();
                    assert!(diagnostic.message.contains("`application_b`"), "{report}");
                    assert!(diagnostic.message.contains("`leaf`"), "{report}");
                    assert!(!diagnostic.message.contains("application_a"), "{report}");
                    assert!(!diagnostic.message.contains("unrelated"), "{report}");
                    assert!(plans.is_none(), "{read}: published a denied request");
                    report
                }
            };
            check(&mut db, std::slice::from_ref(&a), true);
            assert!(!init_ingot(&mut db, &b));
            assert!(!init_ingot(&mut db, &unrelated));
            check(&mut db, &[a.clone(), b.clone()], false);
            check(&mut db, &[b.clone(), a.clone()], false);
            check(&mut db, std::slice::from_ref(&b), false);
            check(&mut db, std::slice::from_ref(&a), true);
            let denied_before = check(&mut db, &[a.clone(), b.clone(), unrelated.clone()], false);
            check(&mut db, &[a.clone(), unrelated.clone()], true);

            let file = package_file(&db, &a);
            let before = snapshot(&db, file, app, Some("::N"), diagnostics(&db, file));
            manifest(&root.join("unrelated"), "unrelated", leaf_grant);
            assert!(!init_ingot(&mut db, &unrelated));
            let denied_after = check(&mut db, &[a.clone(), b, unrelated.clone()], false);
            assert_eq!(
                denied_before, denied_after,
                "{read}: unrelated grant changed the denial"
            );
            check(&mut db, &[a.clone(), unrelated], true);
            let after = snapshot(&db, file, app, Some("::N"), diagnostics(&db, file));
            assert_eq!(
                before, after,
                "{read}: independent manifest edit changed the consumer"
            );
        }
    }
}

#[test]
fn same_provider_keeps_evidence_for_each_placement() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    package(
        root,
        "leaf",
        "",
        "unsafe const fn raw() -> u256 { 7 }\n         pub const fn through() -> u256 { unsafe { raw() } }\n",
    );
    let source = format!(
        "{}{REQUEST}\n{SECOND}\n",
        provider("let n = leaf::through()\nquote { pub const N: u256 = ${n} }")
    );
    let shared = package(
        root,
        "shared",
        "leaf = { path = \"../leaf\", allow_unsafe = true }\n",
        &source,
    );
    let caller = "pub const fn answer() -> u256 { shared::numbers::N + shared::more::N }";
    let allowed = package(
        root,
        "application_a",
        "shared = { path = \"../shared\", allow_unsafe = true }\n",
        caller,
    );
    let denied = package(
        root,
        "application_b",
        "shared = { path = \"../shared\" }\n",
        caller,
    );
    let mut db = new_db();
    assert!(!init_ingot(&mut db, &allowed));
    assert!(prepare_ingots(&mut db, std::slice::from_ref(&allowed)).unwrap());
    assert_eq!(answer(&db, package_file(&db, &allowed)), "14");

    assert!(!init_ingot(&mut db, &denied));
    let failure = prepare_ingots(&mut db, &[allowed, denied]).unwrap_err();
    let report = failure.located(&db);
    let mut requests: Vec<_> = failure
        .individual_errors()
        .map(|error| {
            let diagnostic = error
                .authored_diagnostic()
                .expect("structured evidence denial");
            assert_eq!(diagnostic.error_code, access_code(), "{report}");
            assert!(diagnostic.message.contains("`application_b`"), "{report}");
            assert!(diagnostic.message.contains("`leaf`"), "{report}");
            assert!(!diagnostic.message.contains("`application_a`"), "{report}");
            assert_eq!(error.file, shared.join("src/lib.fe").unwrap());
            syntax(&source, error.range())
        })
        .collect();
    requests.sort_unstable();
    assert_eq!(requests, [SECOND, REQUEST], "{report}");
    let file = package_file(&db, &shared);
    assert!(common::generation::plans_for(&db, file, Stage::Prepared).is_none());
}

fn diagnostics(db: &DriverDataBase, file: File) -> String {
    let ingot = db.top_mod(file).ingot(db);
    let hir = db.run_on_ingot(ingot);
    let mut diagnostics = hir.format_diags(db);
    if !hir.has_errors(db) {
        diagnostics.push_str(&db.format_complete_diagnostics(&db.mir_diagnostics_for_ingot(ingot)));
    }
    diagnostics
}

fn generation_diagnostics(db: &DriverDataBase, error: &GenerationError) -> Vec<CompleteDiagnostic> {
    GenerationError::merged_errors([error])
        .iter()
        .flat_map(|error| error.complete_diagnostics(db))
        .collect()
}

fn check_file(db: &mut DriverDataBase, file: File) -> Vec<CompleteDiagnostic> {
    match prepare_file(db, file) {
        Ok(_) => {
            let mut diagnostics = hir_diagnostics(db, file);
            if !diagnostics
                .iter()
                .any(|diag| diag.severity == Severity::Error)
            {
                let ingot = db.top_mod(file).ingot(db);
                diagnostics.extend(db.mir_diagnostics_for_ingot(ingot));
            }
            diagnostics
        }
        Err(error) => generation_diagnostics(db, &error),
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SourceRange {
    file: Url,
    start: u32,
    end: u32,
}

impl SourceRange {
    fn range(&self) -> parser::TextRange {
        parser::TextRange::new(self.start.into(), self.end.into())
    }
}

fn range_key(db: &DriverDataBase, span: Span) -> SourceRange {
    SourceRange {
        file: span.file.url(db).unwrap(),
        start: span.range.start().into(),
        end: span.range.end().into(),
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Symbol {
    kind: &'static str,
    name: String,
    path: Option<String>,
    definition: Option<SourceRange>,
}

fn symbol<'db>(db: &'db DriverDataBase, view: SymbolView<'db>) -> Option<Symbol> {
    Some(Symbol {
        kind: view.kind().as_str(),
        name: view.name(db)?,
        path: view.pretty_path(db),
        definition: view.def_span(db).map(|span| range_key(db, span)),
    })
}

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    symbols: Vec<Symbol>,
    definitions: Vec<Symbol>,
    diagnostics: String,
}

fn snapshot(
    db: &DriverDataBase,
    file: File,
    source: &str,
    reference: Option<&str>,
    diagnostics: String,
) -> Snapshot {
    let top = db.top_mod(file);
    let mut symbols: Vec<_> = top
        .all_items(db)
        .iter()
        .copied()
        .filter_map(|item| symbol(db, SymbolView::from_item(item)))
        .collect();
    symbols.sort();
    let mut definitions = Vec::new();
    if let Some(reference) = reference {
        let cursor = source.rfind(reference).unwrap() + reference.len() - 1;
        for target in top
            .target_at(db, u32::try_from(cursor).unwrap().into())
            .as_slice()
        {
            if let Target::Scope(scope) = target
                && let Some(symbol) = symbol(db, SymbolView::new(*scope))
            {
                definitions.push(symbol);
            }
        }
        definitions.sort();
    }
    Snapshot {
        symbols,
        definitions,
        diagnostics,
    }
}

fn range_after_prefix(source: &str, prefix: &str, name: &str) -> parser::TextRange {
    let start = source.find(&format!("{prefix}{name}")).unwrap() + prefix.len();
    parser::TextRange::new(
        u32::try_from(start).unwrap().into(),
        u32::try_from(start + name.len()).unwrap().into(),
    )
}

#[test]
fn generated_module_edits_match_a_fresh_database() {
    let packet = provider(
        "let p = ident_of([80, 97, 99, 107, 101, 116])\n\
         let method = ident_of([114, 101, 97, 100])\n\
         quote {\n\
             pub struct ${p} { pub value: u256 }\n\
             impl ${p} { pub const fn ${method}(self) -> u256 { self.value } }\n\
         }",
    );
    let caller = "const fn answer() -> u256 { let p = numbers::Packet { value: 19 }\n p.read() }\n";
    let added = packet.replace("{ self.value }", "{ self.value + 1 }");
    let renamed = added.replace("[114, 101, 97, 100]", "[112, 101, 101, 107]");
    let updated = caller.replace("p.read()", "p.peek()");
    let good = format!("{renamed}\n\n{REQUEST}\n{updated}");
    let duplicated = renamed.replace(
        "pub struct ${p} { pub value: u256 }",
        "pub struct ${p} { pub value: u256 }\npub struct Packet { pub value: u256 }",
    );

    let mut warm = new_db();
    let other = "pub const fn answer() -> u256 { 3 }\n";
    let unrelated = load(&mut warm, "unaffected", other);
    assert!(!prepare_file(&mut warm, unrelated).unwrap());
    let unaffected = snapshot(&warm, unrelated, other, None, diagnostics(&warm, unrelated));

    for (source, method, reference, expected) in [
        (
            format!("{packet}{REQUEST}\n{caller}"),
            Some("read"),
            Some(".read"),
            Some("19"),
        ),
        (
            format!("{added}{REQUEST}\n{caller}"),
            Some("read"),
            Some(".read"),
            Some("20"),
        ),
        (
            format!("{renamed}{REQUEST}\n{caller}"),
            Some("peek"),
            Some(".read"),
            None,
        ),
        (
            format!("{renamed}{REQUEST}\n{updated}"),
            Some("peek"),
            Some(".peek"),
            Some("20"),
        ),
        (good.clone(), Some("peek"), Some(".peek"), Some("20")),
        (format!("{duplicated}\n\n{REQUEST}\n"), None, None, None),
        (format!("{renamed}\n\n"), None, None, None),
        (good, Some("peek"), Some(".peek"), Some("20")),
    ] {
        let file = load(&mut warm, "packet", &source);
        let actual_diagnostics = check_file(&mut warm, file);
        let actual = snapshot(
            &warm,
            file,
            &source,
            reference,
            warm.format_complete_diagnostics(&actual_diagnostics),
        );
        let mut fresh = new_db();
        let fresh_file = load(&mut fresh, "packet", &source);
        let expected_diagnostics = check_file(&mut fresh, fresh_file);
        let cold = snapshot(
            &fresh,
            fresh_file,
            &source,
            reference,
            fresh.format_complete_diagnostics(&expected_diagnostics),
        );
        assert_eq!(actual, cold, "{source}");
        assert_eq!(
            unaffected,
            snapshot(&warm, unrelated, other, None, diagnostics(&warm, unrelated)),
        );

        let methods: Vec<_> = actual
            .symbols
            .iter()
            .filter(|symbol| matches!(symbol.name.as_str(), "read" | "peek"))
            .map(|symbol| symbol.name.as_str())
            .collect();
        if let Some(method) = method {
            assert_eq!(methods, [method], "{source}");
        } else if !source.contains(REQUEST) {
            assert!(methods.is_empty(), "{source}");
            assert!(!actual.symbols.iter().any(|symbol| symbol.name == "numbers"));
            assert!(actual.diagnostics.is_empty(), "{}", actual.diagnostics);
        }

        if let Some(value) = expected {
            assert!(actual.diagnostics.is_empty(), "{}", actual.diagnostics);
            assert_eq!(answer(&warm, file), value, "{source}");
            assert_eq!(actual.definitions.len(), 1, "{actual:?}");
            let target = &actual.definitions[0];
            let published = actual
                .symbols
                .iter()
                .find(|symbol| symbol.name == method.unwrap())
                .unwrap();
            assert_eq!(target, published, "{source}");
            let definition = target.definition.as_ref().unwrap();
            assert_eq!(file.url(&warm), Some(definition.file.clone()));
            assert!(
                syntax(&source, definition.range()).contains("fn ${method}")
                    || syntax(&source, definition.range()).contains("ident_of"),
                "{definition:?}",
            );
            let header = actual
                .symbols
                .iter()
                .find(|symbol| symbol.name == "numbers")
                .unwrap();
            assert_eq!(
                syntax(&source, header.definition.as_ref().unwrap().range()),
                REQUEST
            );
        } else if reference.is_some() {
            let errors: Vec<_> = actual_diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity == Severity::Error)
                .collect();
            let [missing] = errors.as_slice() else {
                panic!(
                    "expected one missing-method diagnostic:\n{}",
                    actual.diagnostics
                );
            };
            assert_eq!(
                missing.error_code,
                GlobalErrorCode::new(DiagnosticPass::NameResolution, 10)
            );
            assert!(
                missing.message.contains("no method named `read`"),
                "{}",
                actual.diagnostics
            );
            let primary = missing
                .sub_diagnostics
                .iter()
                .find(|label| label.is_primary())
                .and_then(|label| label.span.as_ref())
                .expect("located missing-method primary label");
            assert_eq!(primary.file, file);
            assert_eq!(primary.range, range_after_prefix(&source, "p.", "read"));
            assert!(actual.definitions.is_empty(), "{actual:?}");
        } else if source.contains(REQUEST) {
            let conflicts: Vec<_> = actual_diagnostics
                .iter()
                .filter(|diag| {
                    diag.error_code == GlobalErrorCode::new(DiagnosticPass::TypeDefinition, 100)
                })
                .collect();
            assert_eq!(conflicts.len(), 1, "{}", actual.diagnostics);
            let conflict = conflicts[0];
            assert_eq!(conflict.severity, Severity::Error);
            let expected = [
                (true, range_after_prefix(&source, "pub struct ", "${p}")),
                (false, range_after_prefix(&source, "pub struct ", "Packet")),
                (false, range_after_prefix(&source, "", REQUEST)),
            ];
            let labels: Vec<_> = conflict
                .sub_diagnostics
                .iter()
                .map(|label| {
                    let span = label.span.as_ref().expect("located conflict label");
                    assert_eq!(span.file, file, "{}", actual.diagnostics);
                    (label.is_primary(), span.range)
                })
                .collect();
            assert_eq!(labels, expected, "{}", actual.diagnostics);
        }
    }
}

#[test]
fn generated_runtime_permission_uses_the_quotation_writer() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let writer_source = r#"use core::meta::{Code, Item}
unsafe fn raw() -> u256 { 7 }
pub fn written() -> u256 { unsafe { raw() } }
pub const fn fragment() -> Code<Item> {
    quote { pub fn run() -> u256 { unsafe { raw() } } }
}
"#;
    let writer = package(root, "writer", "", writer_source);
    let generated = package(
        root,
        "generated",
        "writer = { path = \"../writer\" }\n",
        &format!(
            "{}{REQUEST}\npub fn answer() -> u256 {{ numbers::run() }}\n",
            provider("writer::fragment()"),
        ),
    );
    let written = package(
        root,
        "written",
        "writer = { path = \"../writer\" }\n",
        "pub fn answer() -> u256 { writer::written() }\n",
    );
    let mut db = new_db();
    let mut permissions = Vec::new();
    for (app, call) in [
        (&generated, "numbers::run()"),
        (&written, "writer::written()"),
    ] {
        assert!(!init_ingot(&mut db, app));
        let prepared = prepare_ingots(&mut db, std::slice::from_ref(app))
            .unwrap_or_else(|error| panic!("{}", error.located(&db)));
        assert_eq!(prepared, app == &generated);

        let app_file = package_file(&db, app);
        let ingot = db.top_mod(app_file).ingot(&db);
        let hir = db.run_on_ingot(ingot);
        assert!(!hir.has_errors(&db), "{}", hir.format_diags(&db));
        let mut errors = db.mir_diagnostics_for_ingot(ingot);
        errors.retain(|diagnostic| diagnostic.severity == Severity::Error);
        assert_eq!(
            errors.len(),
            1,
            "{}",
            db.format_complete_diagnostics(&errors)
        );
        let denial = errors.pop().unwrap();
        assert_eq!(denial.error_code, access_code(), "{denial:?}");
        assert!(denial.message.contains("`writer`"), "{denial:?}");
        let call_span = denial
            .sub_diagnostics
            .iter()
            .find(|label| label.is_primary())
            .and_then(|label| label.span.as_ref())
            .unwrap();
        assert_eq!(call_span.file, app_file);
        assert!(
            syntax(app_file.text(&db).as_str(), call_span.range).contains(call),
            "{denial:?}"
        );
        assert!(
            denial.sub_diagnostics.iter().any(|label| {
                label.message.contains("unsafe code in `writer`")
                    && label
                        .span
                        .as_ref()
                        .is_some_and(|span| span.file == package_file(&db, &writer))
            }),
            "{denial:?}"
        );
        permissions.push((denial.error_code, denial.message, denial.notes));
    }
    assert_eq!(permissions[0], permissions[1]);
}

fn hir_diagnostics(db: &DriverDataBase, file: File) -> Vec<CompleteDiagnostic> {
    let ingot = db.top_mod(file).ingot(db);
    hir::analysis::initialize_analysis_pass()
        .run_on_module_tree(db, hir::lower::module_tree(db, ingot))
        .into_iter()
        .map(|diagnostic| diagnostic.to_complete(db))
        .collect()
}

fn request_ranges(
    diagnostic: &CompleteDiagnostic,
    file: File,
    source: &str,
) -> Vec<parser::TextRange> {
    let mut ranges: Vec<_> = diagnostic
        .sub_diagnostics
        .iter()
        .filter(|label| !label.is_primary())
        .filter_map(|label| label.span.as_ref())
        .filter(|span| span.file == file && [REQUEST, SECOND].contains(&syntax(source, span.range)))
        .map(|span| span.range)
        .collect();
    ranges.sort_by_key(|range| range.start());
    ranges
}

#[test]
fn shared_helper_diagnostics_and_generated_occurrences_follow_their_requests() {
    let cases = [
        (
            r#"const fn helper(_ bad: u256) -> Code<Item> {
                quote { pub fn ${bad}() {} }
            }
"#,
            "helper(0)",
            true,
        ),
        (
            r#"const fn helper() -> Code<Item> {
                quote { pub fn emitted() -> u256 { false } }
            }
"#,
            "helper()",
            false,
        ),
    ];
    for (helper, call, shared_error) in cases {
        let prefix = format!("{}{helper}", provider(call));
        let mut db = new_db();
        for requests in [
            format!("{REQUEST}\n{SECOND}\n"),
            format!("{SECOND}\n{REQUEST}\n"),
            format!("{SECOND}\n\n// The second request moved.\n{REQUEST}\n"),
            format!("\n\n{REQUEST}\n"),
        ] {
            let source = format!("{prefix}{requests}");
            let file = load(&mut db, "occurrences", &source);
            let result = prepare_file(&mut db, file);
            let valid = matches!(result, Ok(true));
            let diagnostics = match result {
                Ok(_) => hir_diagnostics(&db, file),
                Err(error) => generation_diagnostics(&db, &error),
            };
            if !shared_error {
                assert!(valid, "{}", db.format_complete_diagnostics(&diagnostics));
            }
            let errors: Vec<_> = diagnostics
                .iter()
                .filter(|diag| diag.severity == Severity::Error)
                .collect();
            let report = db.format_complete_diagnostics(&diagnostics);
            let expected: Vec<_> = requests
                .lines()
                .filter(|line| [REQUEST, SECOND].contains(line))
                .map(|line| {
                    let start = u32::try_from(source.find(line).unwrap()).unwrap();
                    let end = start + u32::try_from(line.len()).unwrap();
                    parser::TextRange::new(start.into(), end.into())
                })
                .collect();
            if shared_error {
                assert_eq!(errors.len(), 1, "{report}");
                let primary = errors[0].first_span().unwrap();
                assert_eq!(primary.file, file);
                assert!(syntax(&source, primary.range).contains("bad"), "{report}");
                assert_eq!(
                    request_ranges(errors[0], file, &source),
                    expected,
                    "{report}"
                );
            } else {
                assert_eq!(errors.len(), expected.len(), "{report}");
                let mut actual = Vec::new();
                for error in errors {
                    let primary = error.first_span().unwrap();
                    assert_eq!(primary.file, file);
                    assert_eq!(syntax(&source, primary.range), "false", "{report}");
                    let ranges = request_ranges(error, file, &source);
                    assert_eq!(ranges.len(), 1, "{report}");
                    actual.extend(ranges);
                }
                actual.sort_by_key(|range| range.start());
                assert_eq!(actual, expected, "{report}");
            }
        }
    }
}
