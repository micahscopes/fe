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
use core::meta::{Code, Expr, Generate, Item, bind_param, ident_of}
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
    let source = format!(
        "{PRELUDE}\nimpl Generate for Generator {{\nconst fn generate() -> Code<Item> {{\n{body}\n}}\n}}\npub mod result with (Generator)"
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
