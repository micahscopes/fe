use common::{
    InputDb,
    diagnostics::{CompleteDiagnostic, Severity, cmp_complete_diagnostics},
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::{hir_def::Visibility, span::LazySpan};
use url::Url;

const SOURCE: &str = r#"
use core::meta::{Code, Fields, Generate, Item, ident}

const fn storage_fields() -> Code<Fields> {
    let name = ident(b"count", 0, 5)
    quote fields { pub mut ${name}: u256 }
}

const fn message_fields() -> Code<Fields> {
    let name = ident(b"x", 0, 1)
    quote fields { ${name}: u256 }
}

struct Provider {}

impl Generate for Provider {
    const fn generate() -> Code<Item> {
        let msg_name = ident(b"CounterMsg", 0, 10)
        let operation = ident(b"Inc", 0, 3)
        let storage = storage_fields()
        let params = message_fields()
        quote {
            pub msg ${msg_name} {
                #[selector = 0x01020304]
                ${operation} { ${..params}, active: bool } -> u256,
            }

            pub contract Counter {
                ${..storage}
                mut spare: u256,

                recv {
                    ${msg_name}::${operation} { x, active } -> u256 uses (mut count) {
                        if active { count += x }
                        count
                    }
                }
            }
        }
    }
}

pub mod made with (Provider)

fn message() -> made::CounterMsg::Inc {
    made::CounterMsg::Inc { x: 3, active: true }
}
"#;

fn check(source: &str) -> (DriverDataBase, File, Vec<CompleteDiagnostic>) {
    let (_, parse_errors) = parser::parse_source_file(source, parser::RecoveryMode::NoRecover);
    assert!(parse_errors.is_empty(), "{parse_errors:?}\n{source}");
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///generated_entry_fields.fe").unwrap(),
        source.into(),
    );
    let mut diagnostics = match prepare_file(&mut db, file) {
        Ok(prepared) => {
            assert!(prepared);
            let top = db.top_mod(file);
            let mut diagnostics: Vec<_> = hir::analysis::initialize_analysis_pass()
                .run_on_module(&db, top)
                .into_iter()
                .map(|diagnostic| db.complete_diagnostic(diagnostic.as_ref(), top.stage(&db)))
                .collect();
            if diagnostics
                .iter()
                .all(|diag| diag.severity != Severity::Error)
            {
                diagnostics.extend(db.mir_diagnostics_for_ingot(top.ingot(&db)));
            }
            diagnostics
        }
        Err(error) => error
            .individual_errors()
            .flat_map(|failure| failure.complete_diagnostics(&db))
            .collect(),
    };
    diagnostics.retain(|diag| diag.severity == Severity::Error);
    diagnostics.sort_by(cmp_complete_diagnostics);
    diagnostics.dedup();
    (db, file, diagnostics)
}

#[test]
fn generated_entry_fields_share_ordinary_lowering() {
    let (db, file, diagnostics) = check(SOURCE);
    assert!(
        diagnostics.is_empty(),
        "{}",
        db.format_complete_diagnostics(&diagnostics)
    );
    let top = db.top_mod(file);
    let contracts = top.all_contracts(&db);
    let [contract] = contracts.as_slice() else {
        panic!("expected one generated contract");
    };
    let storage = contract.fields(&db);
    let names: Vec<_> = storage
        .values()
        .map(|field| (field.index, field.name.data(&db).as_str(), field.is_mut))
        .collect();
    assert_eq!(names, [(0, "count", true), (1, "spare", true)]);
    assert!(
        contract
            .span()
            .fields()
            .field(0)
            .pub_span()
            .resolve(&db)
            .is_some()
    );
    assert!(
        contract
            .span()
            .fields()
            .field(1)
            .pub_span()
            .resolve(&db)
            .is_none()
    );
    let inc = top
        .all_structs(&db)
        .iter()
        .copied()
        .find(|item| item.name(&db).unwrap().data(&db) == "Inc")
        .expect("generated message variant");
    let params = inc.hir_fields(&db).data(&db);
    let names: Vec<_> = params
        .iter()
        .map(|field| (field.name.unwrap().data(&db).as_str(), field.is_mut))
        .collect();
    assert_eq!(names, [("x", false), ("active", false)]);
    assert!(params.iter().all(|field| field.vis == Visibility::Public));

    for (span, quotation_field) in [
        (
            contract.span().fields().field(0).resolve(&db),
            "pub mut ${name}: u256",
        ),
        (inc.span().fields().field(0).resolve(&db), "${name}: u256"),
    ] {
        let span = span.expect("expanded declaration field span");
        assert_eq!(span.file, file);
        let start = usize::from(span.range.start());
        let end = usize::from(span.range.end());
        let site = format!("quote fields {{ {quotation_field}");
        let expected_start = SOURCE.find(&site).unwrap() + "quote fields { ".len();
        assert_eq!(
            (start, end),
            (expected_start, expected_start + quotation_field.len())
        );
    }
}

#[test]
fn generated_entry_fields_reject_the_wrong_list_category() {
    for fields in [
        "let params = message_fields()",
        "let storage = storage_fields()",
    ] {
        let (binding, _) = fields.split_once(" = ").unwrap();
        let source = SOURCE
            .replace(
                fields,
                &format!("{binding}: Code<Params> = quote params {{ _ x: u256 }}"),
            )
            .replace(
                "Code, Fields, Generate, Item, ident",
                "Code, Fields, Generate, Item, Params, ident",
            );
        let (db, _, diagnostics) = check(&source);
        let report = db.format_complete_diagnostics(&diagnostics);
        assert!(
            report.contains("field list splice requires a `Code<Fields>` splice"),
            "{report}"
        );
    }
}

#[test]
fn generated_entry_fields_enforce_destination_modifiers() {
    for (source, keyword, message) in [
        (
            SOURCE.replace(
                "quote fields { ${name}: u256 }",
                "quote fields { mut ${name}: u256 }",
            ),
            "mut",
            "unsupported `mut` modifier on msg variant field",
        ),
        (
            SOURCE.replace(
                "quote fields { ${name}: u256 }",
                "quote fields { unsafe ${name}: u256 }",
            ),
            "unsafe",
            "only struct and enum variant fields can be `unsafe`",
        ),
        (
            SOURCE.replace("pub mut ${name}: u256", "pub unsafe ${name}: u256"),
            "unsafe",
            "only struct and enum variant fields can be `unsafe`",
        ),
    ] {
        let (db, file, diagnostics) = check(&source);
        let report = db.format_complete_diagnostics(&diagnostics);
        let diagnostic = diagnostics
            .iter()
            .find(|diag| diag.message.contains(message))
            .unwrap_or_else(|| panic!("expected {message:?}\n{report}"));
        let primary = diagnostic
            .sub_diagnostics
            .iter()
            .find(|label| label.is_primary())
            .and_then(|label| label.span.as_ref())
            .expect("field modifier error is located");
        assert_eq!(primary.file, file);
        let start = usize::from(primary.range.start());
        let end = usize::from(primary.range.end());
        assert_eq!(&source[start..end], keyword);
        assert!(source[end..].starts_with(" ${name}: u256"));
    }
}
