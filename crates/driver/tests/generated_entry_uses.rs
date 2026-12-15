use common::{
    InputDb,
    diagnostics::Severity,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::{
    analysis::ty::ty_check::{LocalBinding, check_contract_recv_arm_body},
    span::LazySpan,
};
use url::Url;

const SOURCE: &str = r#"
use core::meta::{Code, Generate, Item, append, empty, ident_of}

const count: u256 = 700
const increment: u256 = 900

mod writer {
    use core::meta::{Code, Expr, Ident, Uses}

    const count: u256 = 701
    const increment: u256 = 901

    pub const fn writable(_ c: Ident) -> Code<Uses> {
        quote uses { mut ${c} }
    }

    pub const fn readable(_ r: Ident) -> Code<Uses> {
        quote uses { ${r}, }
    }

    pub const fn body(_ c: Ident, _ r: Ident) -> Code<Expr> {
        quote {
            ${c} += ${r}
            ${c}
        }
    }
}

struct Provider {}
impl Generate for Provider {
    const fn generate() -> Code<Item> {
        let count_name = ident_of(b"count")
        let increment_name = ident_of(b"increment")
        let write = writer::writable(count_name)
        let read = writer::readable(increment_name)
        let requirements = append(write, quote uses { ${..read} })
        let none = empty<core::meta::Uses>()
        let body = writer::body(count_name, increment_name)
        quote {
            pub msg EntryMsg {
                #[selector = 7]
                Tick {} -> u256,
            }
            pub contract Counter {
                mut count: u256,
                mut increment: u256,
                recv EntryMsg {
                    Tick {} -> u256 uses (${..none}, ${..requirements},) { ${body} }
                }
            }
        }
    }
}
pub mod made with (Provider)
"#;

fn load(source: &str) -> (DriverDataBase, File) {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///generated_entry_uses.fe").unwrap(),
        source.into(),
    );
    (db, file)
}

#[test]
fn generated_requirement_lists_bind_destination_fields_and_body_references() {
    let (mut db, file) = load(SOURCE);
    assert!(prepare_file(&mut db, file).unwrap_or_else(|error| panic!("{}", error.located(&db))));

    let top = db.top_mod(file);
    let ingot = top.ingot(&db);
    let hir = db.run_on_ingot(ingot);
    assert!(!hir.has_errors(&db), "{}", hir.format_diags(&db));
    let semantic = db.mir_diagnostics_for_ingot(ingot);
    assert!(
        semantic
            .iter()
            .all(|diagnostic| diagnostic.severity != Severity::Error),
        "{}",
        db.format_complete_diagnostics(&semantic)
    );

    let contracts = top.all_contracts(&db);
    let [contract] = contracts.as_slice() else {
        panic!("expected one contract");
    };
    let arm = contract.recv(&db, 0).unwrap().arm(&db, 0).unwrap();
    let env = arm.effective_effect_env(&db);
    assert_eq!(env.requirements(&db).len(), 2);

    let (_, typed) = check_contract_recv_arm_body(&db, *contract, 0, 0);
    let body = arm.arm(&db).unwrap().body;
    for (idx, expected_name, writable, expected_syntax) in [
        (0, "count", true, "mut ${c}"),
        (1, "increment", false, "${r}"),
    ] {
        let info = env.resolved_binding(&db, idx).unwrap();
        let name = info.requirement.binding_name;
        assert_eq!(name.data(&db), expected_name);
        assert_eq!(info.requirement.is_mut, writable);
        let field = info.provider.source.contract_field().unwrap();
        assert_eq!(field.contract, *contract);
        assert_eq!(field.index, contract.fields(&db)[&name].index);

        assert!(
            body.exprs(&db).iter().any(|(expr, _)| {
                matches!(
                    typed.expr_binding(expr),
                    Some(LocalBinding::EffectParam { idx: actual_idx, binding_name, is_mut, .. })
                        if actual_idx == idx && binding_name == name && is_mut == writable
                )
            }),
            "{expected_name} must be read through the arm binding"
        );
        let span = contract
            .span()
            .recv(0)
            .arms()
            .arm(0)
            .effects()
            .param_idx(idx)
            .resolve(&db)
            .unwrap();
        assert_eq!(span.file, file);
        assert_eq!(
            SOURCE[usize::from(span.range.start())..usize::from(span.range.end())].trim(),
            expected_syntax
        );
    }
}

#[test]
fn unused_requirement_spread_rejects_fields_at_the_operand() {
    let source = r#"
use core::meta::{Code, Fields, Item}

const fn unused(_ fields: Code<Fields>) -> Code<Item> {
    quote { fn generated() uses (${..fields}) {} }
}
"#;
    let (db, file) = load(source);
    let mut pass = hir::analysis::initialize_analysis_pass();
    let mut errors: Vec<_> = pass
        .run_on_module_tree(
            &db,
            hir::lower::module_tree(&db, db.top_mod(file).ingot(&db)),
        )
        .into_iter()
        .map(|diagnostic| diagnostic.to_complete(&db))
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect();
    errors.sort_by(common::diagnostics::cmp_complete_diagnostics);
    errors.dedup();

    let [diagnostic] = errors.as_slice() else {
        panic!("{}", db.format_complete_diagnostics(&errors));
    };
    assert!(
        diagnostic
            .message
            .contains("requirement list splice requires a `Code<Uses>` splice")
    );
    let span = diagnostic
        .sub_diagnostics
        .iter()
        .find(|label| label.is_primary())
        .and_then(|label| label.span.as_ref())
        .unwrap();
    assert_eq!(span.file, file);
    assert_eq!(
        &source[usize::from(span.range.start())..usize::from(span.range.end())],
        "fields"
    );
}

#[test]
fn requirement_spreads_need_a_whole_parenthesized_list_element() {
    for source in [
        "const fn f() { quote { fn g() uses ${..values} {} } }",
        "const fn f() { quote { fn g() uses (mut ${..values}) {} } }",
        "const fn f() { quote uses { value: own u256 } }",
    ] {
        let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::NoRecover);
        assert!(!errors.is_empty(), "{source}");
    }
    let ordinary = "fn a() {}\nfn b() uses () {}\nfn c() uses Key {}";
    let (_, errors) = parser::parse_source_file(ordinary, parser::RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn generated_function_forwards_spliced_buffer_requirements_to_generic_call() {
    const ROW: &str = "at: Invocation, src: ReadBuffer<0, u32>, dst: mut WriteBuffer<1, u32>, params: ReadBuffer<2, u32>";
    const PRELUDE: &str = r#"
use std::gpu::{Invocation, ReadBuffer, WriteBuffer}

fn dispatch<const D: usize>() uses (ROW) {
    let i = at.global_x() as usize
    dst.store(i, src.load(i) + params.load(D))
}
"#;
    const GENERATED: &str = r#"
use core::meta::{Code, Generate, Item, Uses}
pub struct Provider {}
impl Generate for Provider {
    const fn generate() -> Code<Item> {
        let requirements: Code<Uses> = quote uses { ROW }
        quote {
            pub fn stage() uses (${..requirements}) { dispatch<2>() }
        }
    }
}
pub mod made with (Provider)
"#;
    const WRITTEN: &str = r#"
pub fn stage() uses (ROW) { dispatch<2>() }
"#;

    let check = |entry: &str, row: &str| {
        let source = PRELUDE.replace("ROW", ROW) + &entry.replace("ROW", row);
        let (mut db, file) = load(&source);
        assert_eq!(
            prepare_file(&mut db, file).unwrap_or_else(|e| panic!("{}", e.located(&db))),
            entry == GENERATED
        );
        let ingot = db.top_mod(file).ingot(&db);
        let mut errors: Vec<_> = hir::analysis::initialize_analysis_pass()
            .run_on_module_tree(&db, hir::lower::module_tree(&db, ingot))
            .into_iter()
            .map(|d| d.to_complete(&db))
            .filter(|d| d.severity == Severity::Error)
            .collect();
        errors.sort_by(common::diagnostics::cmp_complete_diagnostics);
        errors.dedup();
        if row == ROW {
            assert!(
                errors.is_empty(),
                "{}",
                db.format_complete_diagnostics(&errors)
            );
            let semantic = db.mir_diagnostics_for_ingot(ingot);
            assert!(
                semantic.iter().all(|d| d.severity != Severity::Error),
                "{}",
                db.format_complete_diagnostics(&semantic)
            );
        } else {
            assert!(!errors.is_empty(), "accepted invalid row {row}");
        }
        errors.into_iter().map(|e| e.message).collect::<Vec<_>>()
    };
    for row in [
        ROW.to_owned(),
        ROW.replace("WriteBuffer<1", "WriteBuffer<3"),
        ROW.replace("mut WriteBuffer", "WriteBuffer"),
    ] {
        assert_eq!(check(WRITTEN, &row), check(GENERATED, &row), "{row}");
    }
}
