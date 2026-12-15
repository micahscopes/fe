use common::{
    InputDb,
    diagnostics::{Severity, SubDiagnostic},
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use parser::TextRange;
use url::Url;

const PATTERN: &str = r#"
use core::meta::{Code, Generate, Item}

pub struct Provider {}
impl Generate for Provider {
    const fn generate() -> Code<Item> {
        let fields = quote pat_fields {
            misspelled: _,
        }
        quote {
            pub struct Pair { pub amount: u256 }
            pub fn read(_ pair: Pair) {
                match pair { Pair { ${..fields}, .. } => (), _ => (), }
            }
        }
    }
}
pub mod made with (Provider)
"#;

const CALLBACK: &str = r#"
struct Runtime {}
const fn apply<F: Fn(u256) -> u256>(_ f: F, _ x: u256) -> u256 uses F::E { f(x) }
fn requires<const N: u256>() where { apply(Runtime {}, N) > 0 } {}
pub fn demand() { requires<41>() }

impl Fn(u256) -> _ for Runtime {
    uses E = ()
    type Out = u256
    fn call(self, _ x: u256) -> u256 { x + 1 }
}
"#;

fn database() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn labels(
    db: &mut DriverDataBase,
    url: &Url,
    source: &str,
    generated: bool,
    message: &str,
    expected: &[(&str, &str)],
) -> Vec<(Url, TextRange)> {
    let (_, parse_errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(parse_errors.is_empty(), "{parse_errors:?}");
    let file = db.workspace().update(db, url.clone(), source.to_owned());
    assert_eq!(
        prepare_file(db, file).unwrap_or_else(|error| panic!("{}", error.located(db))),
        generated
    );

    let ingot = db.top_mod(file).ingot(db);
    let diagnostics: Vec<_> = hir::analysis::initialize_analysis_pass()
        .run_on_module_tree(db, hir::lower::module_tree(db, ingot))
        .into_iter()
        .map(|diagnostic| diagnostic.to_complete(db))
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect();
    let mut matching = diagnostics.iter().filter(|diag| diag.message == message);
    let diagnostic = matching
        .next()
        .unwrap_or_else(|| panic!("{}", db.format_complete_diagnostics(&diagnostics)));
    assert!(matching.next().is_none(), "ambiguous diagnostic {message}");

    expected
        .iter()
        .map(|&(message, excerpt)| {
            let matches = |label: &&SubDiagnostic| {
                if message.is_empty() {
                    label.is_primary()
                } else {
                    label.message == message
                }
            };
            let mut matching = diagnostic.sub_diagnostics.iter().filter(matches);
            let span = matching
                .next()
                .and_then(|label| label.span.as_ref())
                .unwrap();
            assert!(matching.next().is_none(), "ambiguous label {message}");
            assert_eq!(span.file, file);
            let start = usize::from(span.range.start());
            let end = usize::from(span.range.end());
            assert!(
                source[start..end].contains(excerpt),
                "expected {excerpt:?} in {:?}",
                &source[start..end]
            );
            (span.file.url(db).unwrap(), span.range)
        })
        .collect()
}

#[test]
fn classic_diagnostic_labels_follow_source_only_edits() {
    for (name, source, generated, diagnostic, expected, before) in [
        (
            "pattern",
            PATTERN,
            true,
            "specified field not found",
            &[("field `misspelled` not found", "misspelled: _")][..],
            "            misspelled: _,",
        ),
        (
            "predicate",
            CALLBACK,
            false,
            "const requirement is not satisfied",
            &[
                ("selected implementation is not a `const fn`", "call"),
                ("required by this predicate", "apply(Runtime {}, N) > 0"),
                ("", "requires<41>"),
            ][..],
            "    fn call(self, _ x: u256) -> u256 { x + 1 }",
        ),
    ] {
        let url = Url::parse(&format!("file:///classic-warm-labels/{name}.fe")).unwrap();
        let edit = source.find(before).unwrap();
        let mut amended = source.to_owned();
        amended.insert(edit, '\n');

        let mut warm = database();
        let initial = labels(&mut warm, &url, source, generated, diagnostic, expected);
        let updated = labels(&mut warm, &url, &amended, generated, diagnostic, expected);
        let fresh = labels(
            &mut database(),
            &url,
            &amended,
            generated,
            diagnostic,
            expected,
        );
        assert_eq!(updated, fresh, "{name}");
        for (index, ((old_file, old), (new_file, new))) in initial.iter().zip(&updated).enumerate()
        {
            assert_eq!(old_file, &url);
            assert_eq!(new_file, &url);
            if index == 0 {
                assert_eq!(usize::from(new.start()), usize::from(old.start()) + 1);
                assert_eq!(usize::from(new.end()), usize::from(old.end()) + 1);
                let start = usize::from(new.start());
                let end = usize::from(new.end());
                assert_eq!(&amended[start..end], expected[index].1);
            } else {
                assert_eq!(old, new, "{name} label {}", expected[index].0);
            }
        }
    }
}
