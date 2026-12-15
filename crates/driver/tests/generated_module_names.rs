use std::path::Path;

use common::{
    InputDb,
    diagnostics::{CompleteDiagnostic, Severity},
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{
    DriverDataBase,
    generation::{prepare_file, prepare_ingots},
    init_ingot,
};
use hir::analysis::{
    diagnostics::DiagnosticVoucher,
    semantic::{
        CtfeError, EvalFailure, EvalOutcome, GenericSubst, eval_body_owner_const_with_args,
    },
    ty::ty_check::BodyOwner,
};
use url::Url;

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn check(source: &str, expected: Result<&str, &str>) {
    let parse_errors = parser::parse_source_file(source, parser::RecoveryMode::Recover).1;
    assert!(parse_errors.is_empty(), "{parse_errors:?}\n{source}");
    let mut db = new_db();
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///generated-module-names/input.fe").unwrap(),
        source.into(),
    );
    let diagnostics = match prepare_file(&mut db, file) {
        Ok(_) => diagnostics(&db, file),
        Err(error) => error.located(&db).to_string(),
    };
    assert_result(&db, file, &diagnostics, expected, source);
}

fn diagnostics(db: &DriverDataBase, file: File) -> String {
    db.run_on_ingot(db.top_mod(file).ingot(db)).format_diags(db)
}

fn assert_result(
    db: &DriverDataBase,
    file: File,
    diagnostics: &str,
    expected: Result<&str, &str>,
    source: &str,
) {
    match expected {
        Ok(value) => {
            assert!(diagnostics.is_empty(), "{diagnostics}\n{source}");
            let semantic = db.mir_diagnostics_for_ingot(db.top_mod(file).ingot(db));
            assert!(
                semantic.is_empty(),
                "{}\n{source}",
                db.format_complete_diagnostics(&semantic)
            );
            let answer = db
                .top_mod(file)
                .all_funcs(db)
                .iter()
                .copied()
                .find(|func| {
                    func.name(db)
                        .to_opt()
                        .is_some_and(|name| name.data(db) == "answer")
                })
                .unwrap();
            let owner = BodyOwner::Func(answer, None);
            let result = eval_body_owner_const_with_args(
                db,
                owner,
                GenericSubst::for_body_owner(db, owner, Vec::new()),
                Vec::new(),
            );
            match result.outcome {
                EvalOutcome::Ready(actual) => {
                    assert_eq!(actual.pretty_print(db), value, "{source}");
                }
                EvalOutcome::Failed(EvalFailure::Ctfe(error)) => {
                    let mut terminal = &error;
                    while let CtfeError::CalleeError { source, .. } = terminal {
                        terminal = source;
                    }
                    if let CtfeError::BodyCheckFailed { diagnostic, .. } = terminal {
                        let diagnostic = diagnostic.diag(db).to_complete(db);
                        panic!(
                            "{}\n{source}",
                            db.format_complete_diagnostics(&[diagnostic])
                        );
                    }
                    panic!("unexpected evaluation failure {error:?}\n{source}");
                }
                other => panic!("unexpected evaluation outcome {other:?}\n{source}"),
            }
        }
        Err(message) => assert!(diagnostics.contains(message), "{diagnostics}\n{source}"),
    }
}

fn module_source(support: &str, body: &str, consumer: &str) -> String {
    format!(
        "
use core::meta::{{Code, Generate, Item, append, empty, ident_of}}
{support}
pub struct Provider {{}}
impl Generate for Provider {{
    const fn generate() -> Code<Item> {{
        {body}
    }}
}}
pub mod numbers with (Provider)
{consumer}
"
    )
}

const WRITER: &str = r#"
pub mod w {
    use core::meta::{Code, Item, ident_of}
    const N: u256 = 3

    pub const fn get_item() -> Code<Item> {
        let n = ident_of([78])
        quote { pub const fn get() -> u256 { REFERENCE } }
    }
}
"#;

fn constant_case(writer_import: &str, neighbor: &str, consumer: &str) -> String {
    module_source(
        &format!("{writer_import}\nconst N: u256 = 40"),
        &format!(
            "let getter = w::get_item()
             quote {{
                 const marker: u8 = 0
                 {neighbor}
                 ${{getter}}
             }}"
        ),
        consumer,
    )
}

#[test]
fn private_constants_retain_their_writer() {
    let literal = WRITER.replace("REFERENCE", "N");
    let computed = WRITER.replace("REFERENCE", "${n}");
    let answer = "const fn answer() -> u256 { numbers::get() }";
    let neighbor = "pub const N: u256 = 9";

    check(&constant_case(&literal, neighbor, answer), Ok("3"));
    check(&constant_case(&literal, "", answer), Ok("3"));
    check(&constant_case(&computed, neighbor, answer), Ok("9"));
    check(
        &constant_case(&computed, "", answer),
        Err("undefined variable `N`"),
    );
    check(
        &constant_case(&literal, neighbor, "const fn answer() -> u256 { w::N }"),
        Err("`N` is not visible"),
    );
    check(
        "const N: u256 = 40\nmod ordinary { const fn get() -> u256 { N } }",
        Err("undefined variable `N`"),
    );
    let qualified = WRITER.replace("REFERENCE", "ingot::w::N");
    compare_ordinary_error(
        &constant_case(&qualified, neighbor, answer),
        &format!(
            "{literal}\npub mod numbers {{ pub const fn get() -> u256 {{ ingot::w::N }} }}\n{answer}"
        ),
        "`N` is not visible",
    );
}

fn write_package(directory: &Path, manifest: &str, source: &str) -> Url {
    let src = directory.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(directory.join("fe.toml"), manifest).unwrap();
    std::fs::write(src.join("lib.fe"), source).unwrap();
    Url::from_directory_path(directory.canonicalize().unwrap()).unwrap()
}

#[test]
fn private_constants_retain_their_writer_across_packages() {
    let temp = tempfile::tempdir().unwrap();
    for (index, (reference, neighbor, consumer, expected)) in [
        ("N", "pub const N: u256 = 9", "numbers::get()", Ok("3")),
        ("N", "", "numbers::get()", Ok("3")),
        ("${n}", "pub const N: u256 = 9", "numbers::get()", Ok("9")),
        ("${n}", "", "numbers::get()", Err("undefined variable `N`")),
        (
            "N",
            "pub const N: u256 = 9",
            "w::N",
            Err("`N` is not visible"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = temp.path().join(index.to_string());
        write_package(
            &dir.join("writer"),
            "[ingot]\nname = \"writer\"\nversion = \"0.1.0\"\n",
            &WRITER.replace("REFERENCE", reference),
        );
        let source = constant_case(
            "use writer::w",
            neighbor,
            &format!("const fn answer() -> u256 {{ {consumer} }}"),
        );
        let app = write_package(
            &dir.join("app"),
            "[ingot]\nname = \"app\"\nversion = \"0.1.0\"\n\
             [dependencies]\nwriter = { path = \"../writer\" }\n",
            &source,
        );
        let mut db = new_db();
        assert!(!init_ingot(&mut db, &app));
        let file = db
            .workspace()
            .get(&db, &app.join("src/lib.fe").unwrap())
            .unwrap();
        let diagnostics = match prepare_ingots(&mut db, std::slice::from_ref(&app)) {
            Ok(_) => diagnostics(&db, file),
            Err(error) => error.located(&db).to_string(),
        };
        assert_result(&db, file, &diagnostics, expected, &source);
    }
}

const ROW: &str = "pub struct Row { pub n: u8 }";
const MAKE_ROW: &str = "pub const fn mk() -> Row { Row { n: 1 } }";

fn row_answer(row_type: &str) -> String {
    format!(
        "const fn answer() -> u8 {{\n\
             let row: {row_type} = numbers::mk()\n\
             row.n\n\
         }}"
    )
}

#[test]
fn quoted_declarations_bind_only_their_fragment() {
    let joined = format!("quote {{\n{MAKE_ROW}\n{ROW}\n}}");
    let split = format!(
        "let maker = quote {{ {MAKE_ROW} }}\nlet row = quote {{ {ROW} }}\nappend(row, maker)"
    );
    for (body, row_type, expected) in [
        (&joined, "numbers::Row", Ok("1")),
        (&joined, "Row", Err("type mismatch")),
        (&split, "Row", Ok("1")),
        (&split, "numbers::Row", Err("type mismatch")),
    ] {
        check(&module_source(ROW, body, &row_answer(row_type)), expected);
    }
    check(
        &module_source("", &split, &row_answer("numbers::Row")),
        Err("`Row` is not found"),
    );

    let explicit_maker = MAKE_ROW.replace("Row", "${r}");
    let setup = format!(
        "let r = ident_of([82, 111, 119])
         let maker = quote {{ {explicit_maker} }}
         let row = quote {{ {ROW} }}
         let blank = empty<Item>()"
    );
    for composition in [
        "append(row, maker)",
        "append(maker, row)",
        "append(append(row, blank), maker)",
        "append(row, append(blank, maker))",
    ] {
        let body = format!("{setup}\n{composition}");
        for writer in ["", ROW] {
            check(
                &module_source(writer, &body, &row_answer("numbers::Row")),
                Ok("1"),
            );
        }
    }

    let nested = format!(
        "quote {{
            {ROW}
            pub mod inner {{
                {MAKE_ROW}
                {ROW}
                pub const fn writer() -> u256 {{ N }}
            }}
            const N: u256 = 9
        }}"
    );
    check(
        &module_source(
            "const N: u256 = 3",
            &nested,
            "const fn answer() -> u256 {
                let row: numbers::inner::Row = numbers::inner::mk()
                row.n as u256 + numbers::inner::writer()
            }",
        ),
        Ok("4"),
    );
}

const PACKET: &str = "pub struct ${p} { pub value: u256 }";
const PACKET_IMPL: &str = "impl ${p} { pub const fn ${read}(self) -> u256 { self.value } }";
const PACKET_NAMES: &str = "
let p = ident_of([80, 97, 99, 107, 101, 116])
let read = ident_of([114, 101, 97, 100])
";

#[test]
fn explicit_paths_use_ordinary_destination_scopes() {
    let helpers = format!(
        "const fn packet() -> Code<Item> {{
             {PACKET_NAMES}
             quote {{ {PACKET} }}
         }}
         const fn methods() -> Code<Item> {{
             {PACKET_NAMES}
             quote {{ {PACKET_IMPL} }}
         }}"
    );
    let direct = "const fn answer() -> u256 { let p = numbers::Packet { value: 19 }\n p.read() }";
    check(
        &module_source(
            "",
            &format!("{PACKET_NAMES}\nquote {{\n{PACKET}\n{PACKET_IMPL}\n}}"),
            direct,
        ),
        Ok("19"),
    );
    let split = "
        let decl = packet()
        let methods = methods()
        let blank = empty<Item>()
    ";
    for fragments in [
        "append(decl, methods)",
        "append(methods, append(blank, decl))",
    ] {
        let body = format!("{split}\n{fragments}");
        check(&module_source(&helpers, &body, direct), Ok("19"));
    }

    let child = "pub mod ops { pub const fn mk() -> PATH { PATH { value: 19 } } }";
    let nested = |module: &str| {
        format!(
            "{PACKET_NAMES}
             {split}
             let child = quote {{ {module} }}
             quote {{
                 const marker: u8 = 0
                 ${{methods}}
                 ${{child}}
                 ${{decl}}
             }}"
        )
    };
    check(
        &module_source(
            &helpers,
            &nested(&child.replace("PATH", "super::${p}")),
            "const fn answer() -> u256 { numbers::ops::mk().read() }",
        ),
        Ok("19"),
    );
    check(
        &module_source(
            &helpers,
            &nested(&format!(
                "pub mod outer {{ {} }}",
                child.replace("PATH", "super::super::${p}")
            )),
            "const fn answer() -> u256 { numbers::outer::ops::mk().read() }",
        ),
        Ok("19"),
    );
    compare_ordinary_error(
        &module_source(&helpers, &nested(&child.replace("PATH", "${p}")), ""),
        &format!(
            "pub mod numbers {{ pub struct Packet {{ pub value: u256 }}\n{} }}",
            child.replace("PATH", "Packet")
        ),
        "`Packet` is not found",
    );

    for (visibility, expected) in [("pub", Ok("19")), ("", Err("`value` is not visible"))] {
        let body = format!(
            "let c = ident_of([99, 104, 105, 108, 100])
             quote {{
                 pub mod child {{ {visibility} const value: u256 = 19 }}
                 pub const fn get() -> u256 {{ ${{c}}::value }}
             }}"
        );
        let source = module_source("", &body, "const fn answer() -> u256 { numbers::get() }");
        match expected {
            Ok(value) => check(&source, Ok(value)),
            Err(message) => compare_ordinary_error(
                &source,
                "pub mod numbers { pub mod child { const value: u256 = 19 }
                 pub const fn get() -> u256 { child::value } }",
                message,
            ),
        }
    }
}

fn compare_ordinary_error(generated: &str, written: &str, cause: &str) {
    let check_error = |source: &str| {
        let parse_errors = parser::parse_source_file(source, parser::RecoveryMode::Recover).1;
        assert!(parse_errors.is_empty(), "{parse_errors:?}\n{source}");
        let mut db = new_db();
        let file = db.workspace().update(
            &mut db,
            Url::parse("file:///generated-module-names/control.fe").unwrap(),
            source.into(),
        );
        prepare_file(&mut db, file).unwrap_or_else(|error| panic!("{}", error.located(&db)));
        let top = db.top_mod(file);
        let mut passes = hir::analysis::initialize_analysis_pass();
        let mut diagnostics: Vec<_> = passes
            .run_on_module(&db, top)
            .into_iter()
            .map(|diagnostic| db.complete_diagnostic(diagnostic.as_ref(), top.stage(&db)))
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect();
        diagnostics.sort_by(common::diagnostics::cmp_complete_diagnostics);
        diagnostics.dedup();
        assert!(!diagnostics.is_empty(), "{source}");
        let report = db.format_complete_diagnostics(&diagnostics);
        assert!(report.contains(cause), "{report}\n{source}");
        let mut keys: Vec<_> = diagnostics
            .into_iter()
            .map(|diagnostic| {
                let label = diagnostic
                    .sub_diagnostics
                    .iter()
                    .find(|label| label.is_primary())
                    .expect("ordinary primary label");
                assert_eq!(label.span.as_ref().expect("located error").file, file);
                (
                    diagnostic.error_code.to_string(),
                    diagnostic.message,
                    label.message.clone(),
                )
            })
            .collect();
        keys.sort_unstable();
        keys
    };
    assert_eq!(check_error(generated), check_error(written));
}

#[test]
fn free_helpers_keep_open_self_and_closed_writer_alias() {
    let support = r#"
type Word = u8

const fn identity_method() -> Code<Item> {
    let p = ident_of([80, 97, 99, 107, 101, 116])
    quote {
        impl ${p} { pub const fn identity(own self) -> Self { self } }
    }
}
const fn writer_word() -> Code<Item> {
    quote { pub const fn word() -> Word { 1 } }
}
"#;
    let body = format!(
        "{PACKET_NAMES}
         let decl = quote {{ {PACKET}
             pub type Word = u16
         }}
         append(decl, append(identity_method(), writer_word()))"
    );
    let consumer = r#"
const fn answer() -> u256 {
    let packet = numbers::Packet { value: 19 }
    let p: numbers::Packet = packet.identity()
    let narrow: u8 = numbers::word()
    let wide: numbers::Word = 256
    p.value + narrow as u256 + wide as u256
}
"#;
    let written = r#"
pub mod numbers {
    pub struct Packet { pub value: u256 }
    impl Packet {
        pub const fn identity(own self) -> Self { self }
    }
    pub type Word = u16
    pub const fn word() -> u8 { 1 }
}
"#;
    check(&format!("{written}\n{consumer}"), Ok("276"));
    check(&module_source(support, &body, consumer), Ok("276"));
}

#[test]
fn identifiers_publish_from_bytes_and_reflection() {
    let support = r#"
use core::meta::{field, field_name, ident, type_of, variant, variant_name}
struct Row { pub value: u8 }
enum Choice { First, Other }
"#;
    for constructor in ["ident_of([65, 66])", "ident([65, 66], 0, 2)"] {
        let body = format!(
            "let name = {constructor}
             let b = ident([65, 66], 1, 2)
             let field = field_name(field(type_of<Row>(), 0))
             let variant = variant_name(variant(type_of<Choice>(), 1))
             quote {{
                 pub const fn ${{name}}() -> u256 {{ 1 }}
                 pub const fn ${{b}}() -> u256 {{ 2 }}
                 pub const fn ${{field}}() -> u256 {{ 4 }}
                 pub const fn ${{variant}}() -> u256 {{ 8 }}
             }}"
        );
        check(
            &module_source(
                support,
                &body,
                "const fn answer() -> u256 {
                    numbers::AB() + numbers::B() + numbers::value() + numbers::Other()
                }",
            ),
            Ok("15"),
        );
    }
}

#[test]
fn invalid_identifier_inputs_report_the_constructor_and_request() {
    let invalid = [
        ("[]", 0),
        ("[95]", 1),
        ("[102, 110]", 2),
        ("[97, 98, 32, 99, 100]", 5),
        ("[97, 58, 58, 98]", 4),
        ("[49, 120]", 2),
        ("[255]", 1),
        ("[97, 0]", 2),
    ];
    let invalid = invalid.into_iter().flat_map(|(bytes, length)| {
        [
            format!("ident_of({bytes})"),
            format!("ident({bytes}, 0, {length})"),
        ]
        .map(|expression| (expression, "expected one Fe identifier"))
    });
    for (expression, cause) in invalid.chain([
        (
            "ident([65, 66], 1, 0)".into(),
            "identifier span out of bounds",
        ),
        (
            "ident([65, 66], 0, 3)".into(),
            "identifier span out of bounds",
        ),
        (
            "field_name(field(type_of<(u8, bool)>(), 0))".into(),
            "reflected field has no named identifier",
        ),
    ]) {
        let body = format!(
            "let name = {expression}
             quote {{ pub const fn ${{name}}() -> u256 {{ 1 }} }}"
        );
        let source = module_source(
            "use core::meta::{field, field_name, ident, type_of}",
            &body,
            "",
        );
        let parse_errors = parser::parse_source_file(&source, parser::RecoveryMode::Recover).1;
        assert!(parse_errors.is_empty(), "{parse_errors:?}\n{source}");
        let mut db = new_db();
        let file = db.workspace().update(
            &mut db,
            Url::parse("file:///generated-module-names/invalid.fe").unwrap(),
            source.clone(),
        );
        let error = prepare_file(&mut db, file).expect_err("invalid identifier must fail");
        let report = error.located(&db);
        let diagnostics: Vec<CompleteDiagnostic> = error
            .individual_errors()
            .flat_map(|error| error.complete_diagnostics(&db))
            .collect();
        let [diagnostic] = diagnostics.as_slice() else {
            panic!("expected one identifier diagnostic: {report}");
        };
        assert_eq!(diagnostic.error_code.to_string(), "19-0000", "{report}");
        assert!(diagnostic.message.contains(cause), "{report}");
        let span = diagnostic.first_span().expect("located constructor error");
        let syntax = |span: &common::diagnostics::Span| {
            assert_eq!(span.file, file);
            &source[usize::from(span.range.start())..usize::from(span.range.end())]
        };
        assert_eq!(syntax(&span), expression, "{report}");
        let requests: Vec<_> = diagnostic
            .sub_diagnostics
            .iter()
            .filter(|label| label.message == "module requested here")
            .filter_map(|label| label.span.as_ref())
            .map(syntax)
            .collect();
        assert_eq!(requests, ["pub mod numbers with (Provider)"], "{report}");
    }
}
