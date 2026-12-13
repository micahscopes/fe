use async_lsp::lsp_types::{
    Diagnostic, DiagnosticRelatedInformation, DiagnosticSeverity, Location, Position, Range, Url,
};
use camino::Utf8Path;
use codespan_reporting::files as cs_files;
use common::{
    InputDb,
    diagnostics::{CompleteDiagnostic, Span, SpanKind, cmp_complete_diagnostics},
    file::{File, IngotFileKind},
    ingot::IngotKind,
};
use driver::DriverDataBase;
use hir::Ingot;
use hir::analysis::{
    initialize_analysis_pass_with_checked_operations, ty::ty_check::AuthoredOperation,
};
use hir::hir_def::HirIngot;
use hir::lower::map_file_to_mod;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::util::{diag_to_lsp, to_lsp_range_from_span};

/// Test-only latch: set to `true` to force the next
/// `handle_files_need_diagnostics` call to panic (simulating an analysis-pass
/// crash). The flag is consumed atomically (swap to false), so only one call
/// panics per arm.
///
/// The check lives in `handle_files_need_diagnostics` (handlers.rs), not in
/// `diagnostics_for_ingot`, so unit tests that call `diagnostics_for_ingot`
/// directly never interact with the latch — only the mock LSP test path does.
#[cfg(test)]
pub(crate) static FORCE_DIAGNOSTIC_PANIC: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Test-only latch: set to `true` to force the next generation preparation call
/// in `Backend` to panic (simulating a preparation crash).
#[cfg(test)]
pub(crate) static FORCE_PREPARATION_PANIC: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Wrapper type to implement codespan Files trait
#[allow(dead_code)]
pub struct LspDb<'a>(pub &'a DriverDataBase);

/// Extension trait for LSP-specific functionality on DriverDataBase
pub trait LspDiagnostics {
    #[cfg(test)]
    fn diagnostics_for_ingot(&self, ingot: Ingot) -> FxHashMap<Url, Vec<Diagnostic>> {
        self.diagnostics_for_ingot_with_operations(ingot, &FxHashSet::default())
    }
    fn diagnostics_for_ingot_with_operations(
        &self,
        ingot: Ingot,
        checked_operations: &FxHashSet<AuthoredOperation>,
    ) -> FxHashMap<Url, Vec<Diagnostic>>;
    #[allow(dead_code)]
    fn file_line_starts(&self, file: File) -> Vec<usize>;
}

impl LspDiagnostics for DriverDataBase {
    fn diagnostics_for_ingot_with_operations(
        &self,
        ingot: Ingot,
        checked_operations: &FxHashSet<AuthoredOperation>,
    ) -> FxHashMap<Url, Vec<Diagnostic>> {
        let t_total = std::time::Instant::now();
        let mut result = FxHashMap::<Url, Vec<Diagnostic>>::default();
        let mut pass_manager =
            initialize_analysis_pass_with_checked_operations(checked_operations.clone());
        let ingot_files = ingot.files(self);
        let is_standalone = ingot.kind(self) == IngotKind::StandAlone;
        let file_count = ingot_files
            .iter()
            .filter(|(_, f)| matches!(f.kind(self), Some(IngotFileKind::Source)))
            .count();

        let mut hir_has_errors = !checked_operations.is_empty()
            && ingot_files.iter().any(|(_, file)| {
                checked_operations
                    .iter()
                    .any(|operation| operation.file() == file)
            });
        for (url, file) in ingot_files.iter() {
            if !matches!(file.kind(self), Some(IngotFileKind::Source)) {
                continue;
            }

            // initialize an empty diagnostic list for this file
            // (to clear any previous diagnostics)
            let file_diags = result.entry(url.clone()).or_default();

            // Note files outside of an ingot, which cannot see other files
            if is_standalone {
                file_diags.push(standalone_file_hint());
            }

            let t_file = std::time::Instant::now();
            let top_mod = map_file_to_mod(self, file);
            let diagnostics = pass_manager.run_on_module(self, top_mod);
            tracing::debug!("[fe:timing]  file {url}: {:?}", t_file.elapsed());
            let mut finalized_diags: Vec<CompleteDiagnostic> =
                diagnostics.iter().map(|d| d.to_complete(self)).collect();
            if finalized_diags
                .iter()
                .any(|d| d.severity == common::diagnostics::Severity::Error)
            {
                hir_has_errors = true;
            }
            finalized_diags.sort_by(cmp_complete_diagnostics);
            for diag in finalized_diags {
                let lsp_diags = diag_to_lsp(self, diag).clone();
                for (uri, more_diags) in lsp_diags {
                    let diags = result.entry(uri.clone()).or_insert_with(Vec::new);
                    diags.extend(more_diags);
                }
            }
        }

        let t_mir = std::time::Instant::now();
        // Skip MIR diagnostics when HIR already has errors: MIR assumes HIR is
        // sound and panics on broken input. Also skip for ingots with no modules.
        let mut mir_diags = if !hir_has_errors && ingot.module_tree(self).root_data().is_some() {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.mir_diagnostics_for_ingot(ingot)
            })) {
                Ok(diags) => diags,
                Err(panic_info) => {
                    if panic_info.is::<salsa::Cancelled>() {
                        std::panic::resume_unwind(panic_info);
                    }
                    let msg = panic_info
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| panic_info.downcast_ref::<String>().map(|s| s.as_str()))
                        .unwrap_or("<non-string panic>");
                    tracing::error!("MIR diagnostics panicked (skipping): {msg}");
                    // Intentional degradation: return empty MIR diagnostics rather
                    // than letting the panic propagate to the outer handler and
                    // losing the HIR diagnostics we already collected. The outer
                    // catch_unwind in handle_files_need_diagnostics is the safety
                    // net for panics that originate before we have any HIR results.
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };
        tracing::debug!("[fe:timing]  MIR diagnostics: {:?}", t_mir.elapsed());
        mir_diags.sort_by(cmp_complete_diagnostics);
        for diag in mir_diags {
            let lsp_diags = diag_to_lsp(self, diag).clone();
            for (uri, more_diags) in lsp_diags {
                let diags = result.entry(uri.clone()).or_insert_with(Vec::new);
                diags.extend(more_diags);
            }
        }

        tracing::debug!(
            "[fe:timing] diagnostics_for_ingot ({file_count} files): {:?}",
            t_total.elapsed()
        );
        result
    }

    fn file_line_starts(&self, file: File) -> Vec<usize> {
        cs_files::line_starts(file.text(self)).collect()
    }
}

impl<'a> cs_files::Files<'a> for LspDb<'a> {
    type FileId = File;
    type Name = &'a Utf8Path;
    type Source = &'a str;

    fn name(&'a self, file_id: Self::FileId) -> Result<Self::Name, cs_files::Error> {
        file_id
            .path(self.0)
            .as_deref()
            .ok_or(cs_files::Error::FileMissing)
    }

    fn source(&'a self, file_id: Self::FileId) -> Result<Self::Source, cs_files::Error> {
        Ok(file_id.text(self.0))
    }

    fn line_index(
        &'a self,
        file_id: Self::FileId,
        byte_index: usize,
    ) -> Result<usize, cs_files::Error> {
        let starts = self.0.file_line_starts(file_id);
        Ok(starts
            .binary_search(&byte_index)
            .unwrap_or_else(|next_line| next_line - 1))
    }

    fn line_range(
        &'a self,
        file_id: Self::FileId,
        line_index: usize,
    ) -> Result<std::ops::Range<usize>, cs_files::Error> {
        let line_starts = self.0.file_line_starts(file_id);

        let start = *line_starts
            .get(line_index)
            .ok_or(cs_files::Error::LineTooLarge {
                given: line_index,
                max: line_starts.len() - 1,
            })?;

        let end = if line_index == line_starts.len() - 1 {
            file_id.text(self.0).len()
        } else {
            *line_starts
                .get(line_index + 1)
                .ok_or(cs_files::Error::LineTooLarge {
                    given: line_index,
                    max: line_starts.len() - 1,
                })?
        };

        Ok(std::ops::Range { start, end })
    }
}

/// Build LSP diagnostics for an ingot whose generation preparation failed.
///
/// Clears diagnostics for every source file of `ingot` while reporting the
/// primary generation error and any secondary related spans.
pub(crate) fn generation_error_diagnostics(
    db: &DriverDataBase,
    ingot: Ingot,
    error: &driver::generation::GenerationError,
) -> FxHashMap<Url, Vec<Diagnostic>> {
    let mut result = FxHashMap::<Url, Vec<Diagnostic>>::default();
    let is_standalone = ingot.kind(db) == IngotKind::StandAlone;
    for (url, file) in ingot.files(db).iter() {
        if !matches!(file.kind(db), Some(IngotFileKind::Source)) {
            continue;
        }
        let file_diags = result.entry(url.clone()).or_default();
        if is_standalone {
            file_diags.push(standalone_file_hint());
        }
    }

    for failure in error
        .individual_errors()
        .filter(|error| error.authored_operation().is_none())
    {
        add_generation_error(db, &mut result, failure);
    }
    result
}

pub(crate) fn add_generation_error(
    db: &DriverDataBase,
    result: &mut FxHashMap<Url, Vec<Diagnostic>>,
    error: &driver::generation::GenerationError,
) {
    if error.authored_diagnostic().is_some() || !error.operation_diagnostics().is_empty() {
        for diagnostic in error
            .authored_diagnostic()
            .into_iter()
            .chain(error.operation_diagnostics())
        {
            if diagnostic.first_span().is_none() {
                let url = error
                    .authored_operation()
                    .and_then(|owner| owner.file().url(db))
                    .unwrap_or_else(|| error.file.clone());
                result.entry(url).or_default().push(Diagnostic {
                    // LSP requires a range even when Fe has no source location.
                    range: Range::default(),
                    severity: Some(crate::util::severity_to_lsp(true, diagnostic.severity)),
                    code: Some(async_lsp::lsp_types::NumberOrString::String(
                        diagnostic.error_code.to_string(),
                    )),
                    source: Some("fe".to_string()),
                    message: format!("{}\nSource location unavailable", diagnostic.message),
                    ..Diagnostic::default()
                });
                continue;
            }
            for (uri, diagnostics) in diag_to_lsp(db, diagnostic.clone()) {
                result.entry(uri).or_default().extend(diagnostics);
            }
        }
        return;
    }
    let range = db
        .workspace()
        .get(db, &error.file)
        .and_then(|file| {
            to_lsp_range_from_span(Span::new(file, error.range(), SpanKind::Original), db).ok()
        })
        .unwrap_or_default();

    let related: Vec<DiagnosticRelatedInformation> = error
        .related()
        .iter()
        .map(|(url, range, message)| (url, *range, message.as_str()))
        .chain(
            error
                .related_request()
                .map(|(url, range)| (url, range, "derive requested here")),
        )
        .map(|(url, rel_range, message)| {
            let lsp_range = db
                .workspace()
                .get(db, url)
                .and_then(|file| {
                    to_lsp_range_from_span(Span::new(file, rel_range, SpanKind::Original), db).ok()
                })
                .unwrap_or_default();
            DiagnosticRelatedInformation {
                location: Location {
                    uri: url.clone(),
                    range: lsp_range,
                },
                message: message.to_owned(),
            }
        })
        .collect();

    result
        .entry(error.file.clone())
        .or_default()
        .push(Diagnostic {
            range,
            severity: Some(DiagnosticSeverity::ERROR),
            code: None,
            source: Some("fe".to_string()),
            message: error.cause.clone(),
            related_information: (!related.is_empty()).then_some(related),
            tags: None,
            code_description: None,
            data: None,
        });
}

/// Creates a hint for standalone files (files outside of an ingot). A standalone file
/// is a valid way to work, so the note is a hint and not a warning.
fn standalone_file_hint() -> Diagnostic {
    Diagnostic {
        range: Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 0,
                character: 0,
            },
        },
        severity: Some(DiagnosticSeverity::HINT),
        code: None,
        source: Some("fe".to_string()),
        message: "This file is not part of an ingot and should be considered isolated from other .fe files."
            .to_string(),
        related_information: None,
        tags: None,
        code_description: None,
        data: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::load_ingot_from_directory;
    use ::test_utils::deadline::run_inputs;
    use common::InputDb;
    use std::{path::PathBuf, time::Duration};

    const FIXTURE: &str = "single_ingot";

    fn fixture_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("test_files")
            .join(FIXTURE)
    }

    fn lib_url() -> Url {
        Url::from_file_path(fixture_path().join("src").join("lib.fe")).unwrap()
    }

    /// Set up the DB from the fixture directory.
    fn setup_db() -> DriverDataBase {
        let mut db = DriverDataBase::default();
        load_ingot_from_directory(&mut db, &fixture_path());
        db
    }

    /// Resolve the ingot for lib.fe and run diagnostics_for_ingot.
    fn run_diagnostics(db: &DriverDataBase) -> FxHashMap<Url, Vec<Diagnostic>> {
        let ingot = db
            .workspace()
            .containing_ingot(db, lib_url())
            .expect("ingot not found");
        db.diagnostics_for_ingot(ingot)
    }

    /// Update file text then run diagnostics (re-resolves ingot after mutation).
    fn update_and_diagnose(
        db: &mut DriverDataBase,
        new_text: &str,
    ) -> FxHashMap<Url, Vec<Diagnostic>> {
        db.workspace().update(db, lib_url(), new_text.to_string());
        run_diagnostics(db)
    }

    /// Regression test: diagnostics_for_ingot must not panic on valid code.
    #[test]
    fn diagnostics_for_valid_ingot_does_not_panic() {
        let db = setup_db();
        let _diags = run_diagnostics(&db);
    }

    #[test]
    fn shared_derive_trust_diagnostics_name_both_applications_in_the_editor() {
        use async_lsp::lsp_types::NumberOrString;
        use common::stdlib::{HasBuiltinCore, HasBuiltinStd};

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let shared = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

pub trait Tag { const fn tag() -> u256 }
pub struct Subject {}
struct Provider {}

impl Derive<trait Tag> for Provider {
    const fn derive(_ subject: Type) -> Code<Item> {
        if leaf::VALUE == 7 {
            quote { const fn tag() -> u256 { 7 } }
        } else {
            quote { const fn tag() -> u256 { 9 } }
        }
    }
}

impl Tag for Subject with (Provider)
"#;
        let leaf = r#"unsafe const fn raw() -> u256 { 7 }
pub const fn through() -> u256 { unsafe { raw() } }
pub const VALUE: u256 = through()
"#;
        let app = r#"use shared::{Subject, Tag}
pub const fn answer() -> u256 { <Subject as Tag>::tag() }
"#;
        let [_, shared_url, first, second] = [
            ("leaf", "", leaf),
            ("shared", "leaf = { path = \"../leaf\", allow_unsafe = true }", shared),
            ("first", "shared = { path = \"../shared\" }", app),
            ("second", "shared = { path = \"../shared\" }", app),
        ]
        .map(|(name, dependencies, source)| {
            let package = root.join(name);
            std::fs::create_dir_all(package.join("src")).unwrap();
            std::fs::write(
                package.join("fe.toml"),
                format!(
                    "[ingot]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[dependencies]\n{dependencies}\n"
                ),
            )
            .unwrap();
            std::fs::write(package.join("src/lib.fe"), source).unwrap();
            Url::from_directory_path(package).unwrap()
        });
        let mut db = DriverDataBase::default();
        db.initialize_builtin_core();
        db.initialize_builtin_std();
        assert!(!driver::init_ingot(&mut db, &first));
        assert!(!driver::init_ingot(&mut db, &second));
        let header_line = shared
            .lines()
            .position(|line| line.starts_with("impl Tag for Subject with"))
            .unwrap() as u32;
        let source = shared_url.join("src/lib.fe").unwrap();
        for roots in [[first.clone(), second.clone()], [second, first]] {
            let error = driver::generation::prepare_ingots(&mut db, &roots)
                .expect_err("both active applications lack permission");
            let ingot = db
                .workspace()
                .containing_ingot(&db, shared_url.clone())
                .unwrap();
            let diagnostics = generation_error_diagnostics(&db, ingot, &error);
            let denials: Vec<_> = diagnostics[&source]
                .iter()
                .filter(|diag| diag.code == Some(NumberOrString::String("16-0015".into())))
                .collect();
            assert_eq!(denials.len(), 2, "{denials:?}");
            for application in ["first", "second"] {
                assert_eq!(
                    denials
                        .iter()
                        .filter(|diag| {
                            diag.range.start.line == header_line
                                && diag.message.contains("leaf")
                                && diag
                                    .message
                                    .contains(&format!("application `{application}`"))
                        })
                        .count(),
                    1,
                    "{denials:?}",
                );
            }
        }
    }

    /// Regression test: diagnostics must survive incomplete/truncated source text,
    /// simulating a user mid-edit (e.g., typing `struct S<T, const N: usize>`).
    #[test]
    fn diagnostics_survive_truncated_source() {
        let mut db = setup_db();
        let _diags = update_and_diagnose(&mut db, "struct S<T, const");
    }

    /// Regression test: diagnostics must survive completely empty file content.
    #[test]
    fn diagnostics_survive_empty_file() {
        let mut db = setup_db();
        let _diags = update_and_diagnose(&mut db, "");
    }

    /// Regression test: diagnostics must survive garbage/non-Fe content.
    #[test]
    fn diagnostics_survive_garbage_content() {
        let mut db = setup_db();
        let _diags = update_and_diagnose(&mut db, "}{}{}{{{{}}}}}(((");
    }

    /// Regression test: simulates the exact "mself" scenario Sean reported —
    /// an intermediate editing state where `self` is being changed to `mut self`.
    #[test]
    fn diagnostics_survive_intermediate_self_edit() {
        let mut db = setup_db();
        let _diags = update_and_diagnose(
            &mut db,
            r#"
struct Foo {
    x: u256
}

impl Foo {
    fn set(mself, val: u256) {
        self.x = val
    }
}
"#,
        );
    }

    /// Regression test: simulates partial generic struct definition.
    #[test]
    fn diagnostics_survive_partial_generic_definition() {
        let mut db = setup_db();
        let _diags = update_and_diagnose(&mut db, "struct S<T, const N:");
    }

    /// Regression test: diagnostics must not crash on incomplete function bodies
    /// during mid-edit states.
    #[test]
    fn diagnostics_survive_partial_function_body() {
        let mut db = setup_db();
        let _diags = update_and_diagnose(
            &mut db,
            r#"
fn foo() -> u256 {
    let x: u256 = 42
    let y: u256 =
"#,
        );
    }

    /// Simulate character-by-character typing of `self` → `mut self` as Sean reported.
    /// Each intermediate state must not panic.
    #[test]
    fn diagnostics_survive_self_to_mut_self_keystroke_sequence() {
        let mut db = setup_db();
        let template = |param: &str| {
            format!(
                "struct Foo {{ x: u256 }}\nimpl Foo {{\n    fn set({param}, val: u256) {{\n        self.x = val\n    }}\n}}"
            )
        };
        // Simulate cursor before "self", typing "mut " one char at a time
        for intermediate in &[
            "self",     // original
            "mself",    // typed 'm' before 'self'
            "muself",   // typed 'u'
            "mutself",  // typed 't'
            "mut self", // typed ' '
        ] {
            let _diags = update_and_diagnose(&mut db, &template(intermediate));
        }
    }

    /// Simulate typing `struct S<T, const N: usize>` character by character.
    #[test]
    fn diagnostics_survive_generic_struct_keystroke_sequence() {
        let mut db = setup_db();
        let steps = [
            "struct S",
            "struct S<",
            "struct S<T",
            "struct S<T,",
            "struct S<T, ",
            "struct S<T, c",
            "struct S<T, co",
            "struct S<T, con",
            "struct S<T, cons",
            "struct S<T, const",
            "struct S<T, const ",
            "struct S<T, const N",
            "struct S<T, const N:",
            "struct S<T, const N: ",
            "struct S<T, const N: u",
            "struct S<T, const N: us",
            "struct S<T, const N: usi",
            "struct S<T, const N: usiz",
            "struct S<T, const N: usize",
            "struct S<T, const N: usize>",
        ];
        for step in &steps {
            let _diags = update_and_diagnose(&mut db, step);
        }
    }

    /// Test rapid successive edits: valid → broken → valid → broken.
    /// This catches bugs where stale salsa cache state causes panics
    /// when transitioning between valid and invalid states.
    #[test]
    fn diagnostics_survive_valid_invalid_transitions() {
        let mut db = setup_db();
        let valid = "struct Foo { x: u256 }\nfn bar() -> u256 { return 1 }";
        let broken_states = [
            "",                  // empty
            "struct",            // keyword only
            "struct {",          // missing name
            "fn (",              // broken fn
            "impl {",            // impl without type
            "struct Foo { x: }", // missing type
            "fn bar() -> { }",   // missing return type
            "use ",              // incomplete use
            "pub ",              // dangling pub
            "let x =",           // top-level let
        ];
        for broken in &broken_states {
            let _diags = update_and_diagnose(&mut db, valid);
            let _diags = update_and_diagnose(&mut db, broken);
        }
    }

    /// Test that formatting doesn't panic on malformed inputs.
    #[test]
    fn format_survives_malformed_inputs() {
        let inputs = [
            "",
            "}{",
            "struct",
            "fn (",
            "struct Foo { x: u256 }",
            "impl Foo { fn set(mself) {} }",
            "struct S<T, const N:",
        ];
        for input in &inputs {
            // format_str should return an error, never panic
            let _ = fmt::format_str(input, &fmt::Config::default());
        }
    }

    /// Fuzz diagnostics with many malformed inputs to find panics and hangs.
    /// Each input runs under a deadline, so an input that loops fails the test
    /// and is named in its message.
    #[test]
    fn fuzz_diagnostics_for_panics_and_hangs() {
        let hand_written = [
            // Sean's reported scenarios
            "impl Foo { fn set(mself, val: u256) { self.x = val } }",
            "struct S<T, const N: usize>",
            "struct S<T, const N:",
            // Edge cases in generics
            "struct S<>",
            "struct S<,>",
            "struct S<T,>",
            "fn f<>() {}",
            "fn f<T: >() {}",
            "fn f() -> <T> {}",
            // Unclosed delimiters
            "fn f() {",
            "fn f() { {",
            "fn f() { { }",
            "struct S { x: u256",
            "impl Foo {",
            "impl Foo { fn f(",
            // Invalid positions
            "return 5",
            "self.x",
            "use ",
            "use foo::",
            "use foo::bar::",
            "pub",
            "pub fn",
            "pub fn f",
            "pub fn f(",
            "pub fn f(x",
            "pub fn f(x:",
            "pub fn f(x: u256",
            "pub fn f(x: u256)",
            "pub fn f(x: u256) {",
            "pub fn f(x: u256) { }",
            // Weird token sequences
            ":::",
            "...",
            "<<<",
            ">>>",
            "+++",
            "***",
            "@@@",
            "###",
            "$$$",
            "%%%",
            // Mixed valid/invalid
            "struct Foo { x: u256 }\nimpl",
            "struct Foo { x: u256 }\nimpl Foo",
            "struct Foo { x: u256 }\nimpl Foo {",
            "struct Foo { x: u256 }\nimpl Foo { fn",
            "struct Foo { x: u256 }\nimpl Foo { fn f",
            "struct Foo { x: u256 }\nimpl Foo { fn f(",
            "struct Foo { x: u256 }\nimpl Foo { fn f(self",
            "struct Foo { x: u256 }\nimpl Foo { fn f(self)",
            "struct Foo { x: u256 }\nimpl Foo { fn f(self) {",
            // Contract-related
            "pub contract",
            "pub contract C",
            "pub contract C {",
            "pub contract C { pub fn",
            // Trait-related
            "trait",
            "trait T",
            "trait T {",
            "trait T { fn f(",
            "impl trait",
            // Enum-related
            "enum",
            "enum E",
            "enum E {",
            "enum E { A(",
        ];

        let mut inputs: Vec<String> = hand_written.map(String::from).into();

        // A single punctuation character, alone and beside a valid item.
        for c in ('!'..='~').filter(char::is_ascii_punctuation) {
            inputs.push(format!("{c}"));
            inputs.push(format!("{c}\nfn f() {{}}"));
            inputs.push(format!("fn f() {{}}\n{c}"));
        }
        // An attribute and the code after it, typed one character at a time.
        let typed = "#[test]\nfn check() {\n    let x: u256 = 1\n}\n\nstruct S { x: u256 }\n";
        inputs.extend(
            typed
                .char_indices()
                .map(|(end, _)| typed[..end].to_string()),
        );
        // Inner attributes that are incomplete or out of place.
        inputs.extend(["#!", "#![", "#![a]", "fn f() {}\n#![a]"].map(String::from));

        // Edits accumulate in one database, as they do while typing. A panic
        // rebuilds it, since its state may be corrupted.
        run_inputs(inputs, Duration::from_secs(30), || {
            let mut db = setup_db();
            move |input: &str| {
                update_and_diagnose(&mut db, input);
            }
        });
    }
}
