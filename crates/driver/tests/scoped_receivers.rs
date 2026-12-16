use common::{
    InputDb,
    diagnostics::{CompleteDiagnostic, Severity},
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::{
    analysis::ty::ty_check::check_contract_recv_arm_body,
    hir_def::{Expr, IdentId, Partial, Pat},
};
use url::Url;

const PRELUDE: &str = r#"
use core::meta::{Code, Expr, Generate, Item, append, bind_param, ident_of}
mod messages {
    pub msg Api {
        #[selector = 0x01]
        Read { amount: u256, enabled: bool } -> u256,
        #[selector = 0x02]
        Other {} -> u256,
    }
}
pub struct Generator {}
const fn read_value(_ amount: Code<Expr>, _ enabled: Code<Expr>) -> Code<Expr> {
    quote { if ${enabled} { ${amount} } else { 0 } }
}
"#;

fn setup(body: &str) -> (DriverDataBase, File) {
    setup_with_support("", body)
}

fn setup_with_support(support: &str, body: &str) -> (DriverDataBase, File) {
    let source = format!(
        "{PRELUDE}\n{support}\nimpl Generate for Generator {{\nconst fn generate() -> Code<Item> {{\n{body}\n}}\n}}\npub mod result with (Generator)"
    );
    let (_, errors) = parser::parse_source_file(&source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///scoped-receivers.fe").unwrap(),
        source,
    );
    (db, file)
}

fn errors(db: &DriverDataBase, file: File) -> Vec<CompleteDiagnostic> {
    let ingot = db.top_mod(file).ingot(db);
    hir::analysis::initialize_analysis_pass()
        .run_on_module_tree(db, hir::lower::module_tree(db, ingot))
        .into_iter()
        .map(|diagnostic| diagnostic.to_complete(db))
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect()
}

#[test]
fn scoped_receiver_nested_same_label_and_repeated_installation() {
    let (mut db, file) = setup(
        r#"
let label = ident_of([120])
let code = bind_param(label, |outer| {
    bind_param(label, |inner| {
        let answer = read_value(outer.value(), inner.value())
        quote {
            pub contract Reader {
                recv messages::Api {
                    Read { amount: ${outer.pattern()}, enabled: ${inner.pattern()} } -> u256 {
                        let x: u256 = 10
                        ${answer} + x
                    }
                    Other {} -> u256 { 0 }
                }
            }
        }
    })
})
quote {
    pub mod left { ${code} }
    pub mod right { ${code} }
}
"#,
    );
    assert!(prepare_file(&mut db, file).unwrap_or_else(|error| panic!("{}", error.located(&db))));
    let diagnostics = errors(&db, file);
    assert!(
        diagnostics.is_empty(),
        "{}",
        db.format_complete_diagnostics(&diagnostics)
    );
    let contracts = db.top_mod(file).all_contracts(&db);
    assert_eq!(contracts.len(), 2);
    let mut identities = std::collections::HashSet::new();
    for contract in contracts {
        let recv = &contract.recvs(&db).data(&db)[0];
        let arm = &recv.arms.data(&db)[0];
        let Partial::Present(Pat::Record(_, fields)) = arm.pat.data(&db, arm.body) else {
            panic!("expected a record receiver pattern");
        };
        let (diagnostics, typed) = check_contract_recv_arm_body(&db, *contract, 0, 0);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(fields.len(), 2);
        for field in fields {
            let Partial::Present(Pat::Path(Partial::Present(path), _)) =
                field.pat.data(&db, arm.body)
            else {
                panic!("expected a local binder");
            };
            let name = path.as_ident(&db).unwrap();
            assert_eq!(name.data(&db), "x");
            assert_ne!(name, IdentId::new(&db, "x".to_owned()));
            assert!(
                identities.insert(name),
                "each token occurrence needs its own identity"
            );
            let binding = typed
                .pat_binding(field.pat)
                .expect("receiver parameter binding");
            let uses = arm.body.exprs(&db).iter().filter(|(id, expr)| {
                matches!(expr, Partial::Present(Expr::Path(Partial::Present(path))) if path.as_ident(&db) == Some(name))
                    && typed.expr_prop(&db, *id).binding == Some(binding)
            }).count();
            assert_eq!(
                uses, 1,
                "the helper use must resolve to the exact receiver parameter"
            );
        }
    }
}

fn refused(body: &str) -> String {
    let (mut db, file) = setup(body);
    match prepare_file(&mut db, file) {
        Err(error) => error.located(&db),
        Ok(_) => db.format_complete_diagnostics(&errors(&db, file)),
    }
}

#[test]
fn scoped_receiver_rejects_escape_without_a_declaration() {
    let report = refused(
        r#"
bind_param(ident_of([120]), |binding| {
    quote { pub const ESCAPED: u256 = ${binding.value()} }
})
"#,
    );
    assert!(
        report.contains("exactly one declaring receiver pattern"),
        "{report}"
    );
}

#[test]
fn scoped_receiver_rejects_sibling_arm_capture() {
    let report = refused(
        r#"
bind_param(ident_of([120]), |binding| {
    quote {
        pub contract Reader {
            recv messages::Api {
                Read { amount: ${binding.pattern()}, enabled: _ } -> u256 { 0 }
                Other {} -> u256 { ${binding.value()} }
            }
        }
    }
})
"#,
    );
    assert!(
        report.contains("may only be used in that receiver arm"),
        "{report}"
    );
}

#[test]
fn scoped_receiver_primitive_is_private() {
    let report = refused(
        r#"
let forged = core::meta::open_recv_binding(ident_of([120]))
quote {}
"#,
    );
    assert!(report.contains("open_recv_binding"), "{report}");
    assert!(
        report.contains("not visible") || report.contains("private"),
        "{report}"
    );
}

#[test]
fn scoped_receiver_rejects_unused_wrong_result_category() {
    let (mut db, file) = setup("quote {}");
    let url = file.url(&db).unwrap();
    let file = db.workspace().update(
        &mut db,
        url,
        format!(
            r#"{PRELUDE}
const fn wrong() -> Code<Expr> {{
    bind_param(ident_of([120]), |x| x.value())
}}
"#
        ),
    );
    let diagnostics = errors(&db, file);
    let report = db.format_complete_diagnostics(&diagnostics);
    assert!(report.contains("ParamResult"), "{report}");
}

#[test]
fn scoped_receiver_requires_an_active_declaration_in_item_code() {
    let (mut db, file) = setup(
        r#"
bind_param(ident_of([120]), |x| quote {
    #[cfg(target = "wasm")]
    pub contract Disabled {
        recv messages::Api {
            Read { amount: ${x.pattern()}, enabled: _ } -> u256 { 0 }
            Other {} -> u256 { 0 }
        }
    }
})
"#,
    );
    fe_driver::project_target::set_target(&mut db, common::compilation::Target::Evm);
    let report = prepare_file(&mut db, file)
        .expect_err("an inactive declaration cannot close a receiver binding")
        .located(&db);
    assert!(
        report.contains("closed receiver binding did not declare a receiver arm parameter"),
        "{report}"
    );
}

#[test]
fn scoped_receiver_warm_edit_matches_fresh_placement() {
    use hir::span::LazySpan;

    fn source(label: u8, first: &str, second: &str, request_first: bool) -> String {
        let (before, after) = if request_first {
            ("pub mod result with (Generator)", "")
        } else {
            ("", "pub mod result with (Generator)")
        };
        format!(
            r#"{before}
{PRELUDE}
impl Generate for Generator {{
    const fn generate() -> Code<Item> {{
        let arms: Code<core::meta::RecvArms> = bind_param(ident_of([{label}]), |x| quote recv_arms {{
            Read {{ amount: ${{x.pattern()}}, enabled: _ }} -> u256 {{ ${{x.value()}} }}
            Other {{}} -> u256 {{ 0 }}
        }})
        quote {{
            pub contract {first} {{ recv messages::Api {{ ${{..arms}} }} }}
            pub contract {second} {{ recv messages::Api {{ ${{..arms}} }} }}
        }}
    }}
}}
{after}"#
        )
    }

    fn snapshot(db: &DriverDataBase, file: File) -> Vec<(String, String, parser::TextRange)> {
        let diagnostics = errors(db, file);
        assert!(
            diagnostics.is_empty(),
            "{}",
            db.format_complete_diagnostics(&diagnostics)
        );
        db.top_mod(file).all_contracts(db).iter().copied().map(|contract| {
            let recv = &contract.recvs(db).data(db)[0];
            let arm = &recv.arms.data(db)[0];
            let Partial::Present(Pat::Record(_, fields)) = arm.pat.data(db, arm.body) else {
                panic!("expected record receiver pattern");
            };
            let pat = fields[0].pat;
            let Partial::Present(Pat::Path(Partial::Present(path), _)) = pat.data(db, arm.body) else {
                panic!("expected generated parameter");
            };
            let name = path.as_ident(db).unwrap();
            let (diagnostics, typed) = check_contract_recv_arm_body(db, contract, 0, 0);
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            let binding = typed.pat_binding(pat).unwrap();
            let paths: Vec<_> = arm.body.exprs(db).iter().filter_map(|(id, expr)| {
                matches!(expr, Partial::Present(Expr::Path(Partial::Present(path))) if path.as_ident(db) == Some(name))
                    .then_some(typed.expr_prop(db, id).binding)
            }).collect();
            assert_eq!(paths, [Some(binding)]);
            let definition = pat.span(arm.body).resolve(db).unwrap();
            assert_eq!(definition.file, file);
            (contract.name(db).unwrap().data(db).to_owned(), name.data(db).to_owned(), definition.range)
        }).collect()
    }

    fn prepare(db: &mut DriverDataBase, source: String) -> File {
        let file = db.workspace().update(
            db,
            Url::parse("file:///scoped-receiver-warm.fe").unwrap(),
            source,
        );
        assert!(prepare_file(db, file).unwrap_or_else(|err| panic!("{}", err.located(db))));
        file
    }

    let (mut warm, _) = setup("quote {}");
    let initial = prepare(&mut warm, source(120, "Left", "Right", false));
    let initial = snapshot(&warm, initial);
    assert_eq!(
        initial
            .iter()
            .map(|item| (item.0.as_str(), item.1.as_str()))
            .collect::<Vec<_>>(),
        [("Left", "x"), ("Right", "x"),]
    );
    let edited = source(121, "Right", "Left", true);
    let updated = prepare(&mut warm, edited.clone());
    let (mut fresh, _) = setup("quote {}");
    let fresh_file = prepare(&mut fresh, edited.clone());
    let updated = snapshot(&warm, updated);
    assert_eq!(updated, snapshot(&fresh, fresh_file));
    assert_eq!(
        updated
            .iter()
            .map(|item| (item.0.as_str(), item.1.as_str()))
            .collect::<Vec<_>>(),
        [("Right", "y"), ("Left", "y"),]
    );
    for (_, _, range) in updated {
        assert_eq!(
            &edited[usize::from(range.start())..usize::from(range.end())],
            "${x.pattern()}"
        );
    }
}

#[test]
fn scoped_item_code_in_blocks_keeps_declarations_and_checks_placement() {
    for (placement, uses_extra) in [
        ("bound", false),
        ("nested", false),
        ("append<Item>(bound, extra)", true),
    ] {
        for (declarations, expected_error) in [
            (
                r#"
contract Reader {
    recv messages::Api {
        Read { amount: ${x.pattern()}, enabled: _ } -> u256 { ${x.value()} }
        Other {} -> u256 { 0 }
    }
}
"#,
                None,
            ),
            (
                "fn wrong() { let ${x.pattern()}: u256 = 1 }",
                Some("receiver binding is outside its receiver"),
            ),
            (
                r#"
#[cfg(target = "wasm")]
contract Disabled {
    recv messages::Api {
        Read { amount: ${x.pattern()}, enabled: _ } -> u256 { 0 }
        Other {} -> u256 { 0 }
    }
}
"#,
                Some("closed receiver binding did not declare a receiver arm parameter"),
            ),
        ] {
            let (open_names, extra_call) = if uses_extra {
                ("keep, tail", "tail()")
            } else {
                ("keep", "")
            };
            let source = format!(
                r#"
let bound: Code<Item> = bind_param(ident_of([120]), |x| quote {{
    {declarations}
    fn keep() {{}}
}})
let nested: Code<Item> = quote {{ ${{bound}} }}
let extra: Code<Item> = quote {{ fn tail() {{}} }}
let code = {placement}
let writer_call: Code<Expr> = quote {{ keep(true) }}
quote({open_names}) {{
    pub fn check() {{
        ${{code}}
        keep()
        ${{writer_call}}
        {extra_call}
    }}
}}
"#
            );
            let (mut db, file) = setup_with_support("fn keep(_ writer: bool) {}", &source);
            fe_driver::project_target::set_target(&mut db, common::compilation::Target::Evm);
            let prepared = prepare_file(&mut db, file);
            if let Some(expected) = expected_error {
                let report = prepared
                    .expect_err("an invalid scoped declaration must prevent publication")
                    .located(&db);
                assert!(report.contains(expected), "{placement}: {report}");
            } else {
                assert!(prepared.unwrap_or_else(|err| panic!("{placement}: {}", err.located(&db))));
                let diagnostics = errors(&db, file);
                assert!(
                    diagnostics.is_empty(),
                    "{placement}: {}",
                    db.format_complete_diagnostics(&diagnostics)
                );
                let top = db.top_mod(file);
                let contracts = top.all_contracts(&db);
                assert_eq!(contracts.len(), 1, "{placement}");
                assert_eq!(contracts[0].name(&db).unwrap().data(&db), "Reader");
                let functions = top.all_funcs(&db);
                assert_eq!(
                    functions
                        .iter()
                        .filter(|func| func.name(&db).unwrap().data(&db) == "keep")
                        .count(),
                    2,
                    "{placement}"
                );
                if uses_extra {
                    assert!(
                        functions
                            .iter()
                            .any(|func| func.name(&db).unwrap().data(&db) == "tail")
                    );
                }
            }
        }
    }
}
