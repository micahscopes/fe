//! Typed splices into the ordinary message and receiver productions.

use common::{
    InputDb,
    diagnostics::Severity,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::{analysis::ty::corelib::resolve_lib_type_path, hir_def::ItemKind, span::LazySpan};
use url::Url;

fn new_db() -> DriverDataBase {
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    db
}

fn load(db: &mut DriverDataBase, name: &str, source: &str) -> File {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    db.workspace().update(
        db,
        Url::parse(&format!("file:///generated-entry-lists/{name}.fe")).unwrap(),
        source.into(),
    )
}

#[test]
fn generated_entry_lists_use_ordinary_abi_and_destination_order() {
    let source = r#"
use core::meta::{Code, Generate, Item, MsgVariants, RecvArms, append, empty}

const fn variants(_ combined: bool) -> Code<MsgVariants> {
    let first = quote msg_variants { #[selector = 31]
                First {} -> u256, }
    let second = quote msg_variants { #[selector = 47]
                Second {} -> u256, }
    if combined {
        append(first, quote msg_variants { ${..second}, })
    } else {
        empty<MsgVariants>()
    }
}

const fn arms(_ combined: bool) -> Code<RecvArms> {
    let first = quote recv_arms { First {} -> u256 { 11 } }
    let second = quote recv_arms { Second {} -> u256 { 22 } }
    if combined {
        append(first, quote recv_arms { ${..second} })
    } else {
        empty<RecvArms>()
    }
}

struct Provider {}
impl Generate for Provider {
    const fn generate() -> Code<Item> {
        let omitted_variants = variants(false)
        let added_variants = variants(true)
        let omitted_arms = arms(false)
        let added_arms = arms(true)
        quote {
            pub msg EntryMsg {
                ${..omitted_variants},
                #[selector = 59]
                Third {} -> u256,
                ${..added_variants},
            }
            pub contract FirstContract {
                recv EntryMsg {
                    ${..omitted_arms}
                    ${..added_arms}
                    Third {} -> u256 { 33 }
                }
            }
            pub contract SecondContract {
                recv EntryMsg {
                    Third {} -> u256 { 44 }
                    ${..added_arms}
                }
            }
        }
    }
}
pub mod entries with (Provider)
"#;
    let mut db = new_db();
    let file = load(&mut db, "entry_lists", source);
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

    let message = top
        .all_mods(&db)
        .into_iter()
        .find(|module| module.name(&db).to_opt().unwrap().data(&db) == "EntryMsg")
        .unwrap();
    let variant_names: Vec<_> = message
        .children_non_nested(&db)
        .filter_map(|item| match item {
            ItemKind::Struct(variant) => Some(variant.name(&db).unwrap().data(&db)),
            _ => None,
        })
        .collect();
    assert_eq!(variant_names, ["Third", "First", "Second"]);

    let contracts = top.all_contracts(&db);
    assert_eq!(contracts.len(), 2);
    let mut spliced_bodies = Vec::new();
    for (contract_name, expected_selectors, first_index) in [
        ("FirstContract", [31, 47, 59], 0),
        ("SecondContract", [59, 31, 47], 1),
    ] {
        let contract = contracts
            .iter()
            .copied()
            .find(|contract| contract.name(&db).unwrap().data(&db) == contract_name)
            .unwrap();
        let abi = resolve_lib_type_path(&db, contract.scope(), "std::abi::Sol").unwrap();
        let recv = contract.recv(&db, 0).unwrap();
        let arms: Vec<_> = recv.arms(&db).collect();
        assert_eq!(arms.len(), 3);
        for (index, (arm, expected_selector)) in arms.iter().zip(expected_selectors).enumerate() {
            assert_eq!(arm.index(&db) as usize, index);
            assert_eq!(
                arm.abi_info(&db, abi).selector_value,
                Some(expected_selector)
            );
        }
        spliced_bodies.push(arms[first_index].arm(&db).unwrap().body);
        let span = contract
            .span()
            .recv(0)
            .arms()
            .arm(first_index)
            .resolve(&db)
            .unwrap();
        assert_eq!(span.file, file);
        assert_eq!(
            source[usize::from(span.range.start())..usize::from(span.range.end())].trim(),
            "First {} -> u256 { 11 }"
        );
    }
    assert_ne!(spliced_bodies[0], spliced_bodies[1]);
}

#[test]
fn unused_entry_list_spreads_require_their_own_categories() {
    for (name, parameter, result, template, marker) in [
        (
            "recv_in_msg",
            "RecvArms",
            "Item",
            "quote { msg M { ${..wrong} } }",
            "MsgVariants",
        ),
        (
            "msg_in_recv",
            "MsgVariants",
            "Item",
            "quote { contract C { recv { ${..wrong} } } }",
            "RecvArms",
        ),
        (
            "enum_in_msg_fragment",
            "Variants",
            "MsgVariants",
            "quote msg_variants { ${..wrong} }",
            "MsgVariants",
        ),
        (
            "match_in_recv_fragment",
            "Arm",
            "RecvArms",
            "quote recv_arms { ${..wrong} }",
            "RecvArms",
        ),
    ] {
        let source = format!(
            "use core::meta::{{Arm, Code, Item, MsgVariants, RecvArms, Variants}}\n\
             const fn unused(_ wrong: Code<{parameter}>) -> Code<{result}> {{ {template} }}\n"
        );
        let mut db = new_db();
        let file = load(&mut db, name, &source);
        let ingot = db.top_mod(file).ingot(&db);
        let mut pass = hir::analysis::initialize_analysis_pass();
        let mut errors: Vec<_> = pass
            .run_on_module_tree(&db, hir::lower::module_tree(&db, ingot))
            .into_iter()
            .map(|diagnostic| diagnostic.to_complete(&db))
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect();
        errors.sort_by(common::diagnostics::cmp_complete_diagnostics);
        errors.dedup();
        let [diagnostic] = errors.as_slice() else {
            panic!("{name}: {}", db.format_complete_diagnostics(&errors));
        };
        assert!(
            diagnostic
                .message
                .contains(&format!("requires a `Code<{marker}>` splice")),
            "{name}: {diagnostic:?}",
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
            "wrong"
        );
    }
}
