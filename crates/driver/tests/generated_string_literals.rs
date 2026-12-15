use common::{
    InputDb,
    diagnostics::Severity,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::{
    analysis::ty::{corelib::resolve_lib_type_path, ty_check::check_func_body},
    hir_def::{Expr, LitKind, Partial},
};
use url::Url;

fn load(source: &str) -> (DriverDataBase, File) {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::NoRecover);
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///generated_string_literals.fe").unwrap(),
        source.into(),
    );
    (db, file)
}

#[test]
fn generated_string_literals_keep_ordinary_selector_and_string_semantics() {
    let source = r#"
use core::meta::{Code, Generate, Item, string_literal}

struct Provider {}
impl Generate for Provider {
    const fn generate() -> Code<Item> {
        let signature = string_literal(b"!inc(uint256)?", 1, 13)
        let text = string_literal([255, 195, 169, 10, 34, 92, 255], 1, 6)
        quote {
            pub msg EntryMsg {
                #[selector = std::abi::sol(${signature})]
                Inc { amount: u256 } -> u256,
            }

            pub contract Counter {
                recv EntryMsg {
                    Inc { amount } -> u256 { amount }
                }
            }

            pub const fn text() -> String<5> { ${text} }
        }
    }
}
pub mod made with (Provider)
"#;
    let (mut db, file) = load(source);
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
    let abi = resolve_lib_type_path(&db, contract.scope(), "std::abi::Sol").unwrap();
    let arm = contract.recv(&db, 0).unwrap().arm(&db, 0).unwrap();
    let info = arm.abi_info(&db, abi);
    assert_eq!(info.selector_signature.as_deref(), Some("inc(uint256)"));
    assert_eq!(info.selector_value, Some(0x812600df));

    let text = top
        .all_funcs(&db)
        .into_iter()
        .find(|func| {
            func.name(&db)
                .to_opt()
                .is_some_and(|name| name.data(&db) == "text")
        })
        .unwrap();
    let (diagnostics, typed) = check_func_body(&db, *text);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let body = text.body(&db).unwrap();
    let literals: Vec<_> = body
        .exprs(&db)
        .keys()
        .filter_map(|expr| {
            let Partial::Present(Expr::Lit(LitKind::String(value))) = expr.data(&db, body) else {
                return None;
            };
            Some((
                value.data(&db).as_str(),
                typed.expr_ty(&db, expr).pretty_print(&db),
            ))
        })
        .collect();
    assert_eq!(literals.len(), 1);
    assert_eq!(literals[0].0, "é\n\"\\");
    assert_eq!(literals[0].1.as_str(), "String<5>");
}

#[test]
fn generated_string_literals_refuse_invalid_byte_intervals() {
    for (operation, expected) in [
        (
            "string_literal([65], 0, 2)",
            "string literal span out of bounds",
        ),
        (
            "string_literal([65], 1, 0)",
            "string literal span out of bounds",
        ),
        (
            "string_literal([255], 0, 1)",
            "string literal span is not valid UTF-8",
        ),
        (
            "string_literal([195, 169], 1, 2)",
            "string literal span is not valid UTF-8",
        ),
    ] {
        let source = format!(
            r#"
use core::meta::{{Code, Generate, Item, string_literal}}

struct Provider {{}}
impl Generate for Provider {{
    const fn generate() -> Code<Item> {{
        let text = {operation}
        quote {{ pub fn text() -> String<1> {{ ${{text}} }} }}
    }}
}}
pub mod made with (Provider)
"#
        );
        let (mut db, file) = load(&source);
        let error = prepare_file(&mut db, file).expect_err("invalid literal construction");
        let report = error.located(&db);
        assert!(report.contains(expected), "{report}");
        assert!(report.contains(operation), "{report}");
    }
}
