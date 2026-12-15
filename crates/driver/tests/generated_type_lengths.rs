use common::{
    InputDb,
    diagnostics::{CompleteDiagnostic, Severity, cmp_complete_diagnostics},
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use url::Url;

fn check(source: &str, expect_request: bool) -> Vec<CompleteDiagnostic> {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{errors:?}\n{source}");

    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///generated_type_lengths.fe").unwrap(),
        source.into(),
    );
    let mut errors: Vec<_> = match prepare_file(&mut db, file) {
        Err(error) => {
            assert!(expect_request, "{}", error.located(&db));
            error
                .individual_errors()
                .flat_map(|error| error.complete_diagnostics(&db))
                .collect()
        }
        Ok(prepared) => {
            assert_eq!(prepared, expect_request, "{source}");
            let top = db.top_mod(file);
            let mut diagnostics: Vec<_> = hir::analysis::initialize_analysis_pass()
                .run_on_module(&db, top)
                .into_iter()
                .map(|diag| db.complete_diagnostic(diag.as_ref(), top.stage(&db)))
                .collect();
            if diagnostics
                .iter()
                .all(|diag| diag.severity != Severity::Error)
            {
                diagnostics.extend(db.mir_diagnostics_for_ingot(top.ingot(&db)));
            }
            diagnostics
        }
    };
    errors.retain(|diag| diag.severity == Severity::Error);
    errors.sort_by(cmp_complete_diagnostics);
    errors.dedup();
    errors
}

#[test]
fn generated_lengths_fill_const_arguments_and_array_types() {
    let source = r#"
use core::meta::{Code, Generate, Item, Ty}

pub struct Packet<const N: usize> { pub bytes: [u8; N] }
struct Provider {}

const fn packet(_ width: usize) -> Code<Ty> {
    quote type { Packet<{ ${width} + 1 }> }
}

const fn row(_ width: usize) -> Code<Ty> {
    let byte = quote type { u8 }
    quote type { [${byte}; ${width}] }
}

impl Generate for Provider {
    const fn generate() -> Code<Item> {
        let width: usize = 3
        let p = packet(width)
        let r = row(width)
        quote {
            pub type Payload = ${p}
            pub type Row = ${r}
        }
    }
}
pub mod made with (Provider)

pub fn payload(_ value: own made::Payload) -> Packet<4> { value }
pub fn row_value() -> made::Row { [1 as u8, 2, 3] }
"#;
    let errors = check(source, true);
    assert!(errors.is_empty(), "{errors:?}");
}

fn generated_type(operand: &str, ty: &str) -> String {
    format!(
        r#"use core::meta::{{Code, Generate, Item, type_of}}
pub struct Packet<const N: usize> {{}}
struct Provider {{}}
impl Generate for Provider {{
    const fn generate() -> Code<Item> {{
        let width = {operand}
        let ty = quote type {{ {ty} }}
        quote {{ pub type Payload = ${{ty}} }}
    }}
}}
pub mod made with (Provider)
"#
    )
}

#[test]
fn generated_lengths_require_scalar_holes_and_the_declared_const_type() {
    let errors = check(&generated_type("type_of<u8>()", "[u8; ${width}]"), true);
    let [error] = errors.as_slice() else {
        panic!("expected one expression-hole error, got {errors:?}");
    };
    assert_eq!(error.error_code.to_string(), "19-0000");
    assert!(
        error.message.contains("expression quotation hole requires"),
        "{error:?}"
    );

    for (quoted, written) in [
        ("Packet<{ ${width} }>", "Packet<{ true }>"),
        ("[u8; ${width}]", "[u8; true]"),
    ] {
        let authored =
            format!("pub struct Packet<const N: usize> {{}}\npub type Payload = {written}");
        let expected = check(&authored, false);
        let actual = check(&generated_type("true", quoted), true);
        let ([expected], [actual]) = (expected.as_slice(), actual.as_slice()) else {
            panic!("expected a single ordinary const type error: {expected:?}; {actual:?}");
        };
        assert_eq!(actual.error_code, expected.error_code);
        assert_eq!(actual.message, expected.message);
    }
}

#[test]
fn generated_lengths_do_not_admit_a_bare_constructor() {
    let errors = check(&generated_type("4 as usize", "Packet"), true);
    let [error] = errors.as_slice() else {
        panic!("expected one constructor kind error, got {errors:?}");
    };
    assert!(
        error.message.contains("kind"),
        "expected a kind error: {error:?}"
    );
}
