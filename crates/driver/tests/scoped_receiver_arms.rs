use common::{
    InputDb,
    file::File,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::{
    analysis::ty::{corelib::resolve_lib_type_path, ty_check::check_contract_recv_arm_body},
    hir_def::{Expr, IdentId, Partial, Pat},
    span::LazySpan,
};
use url::Url;

const SUPPORT: &str = r#"
use core::meta::{Code, Expr, Generate, Item, RecvArms, append, bind_param, ident_of}
mod messages {
    pub msg Api {
        #[selector = 1]
        Read { amount: u256, enabled: bool } -> u256,
        #[selector = 2]
        Other {} -> u256,
    }
}
pub struct Generator {}
const fn read_value(_ amount: Code<Expr>, _ enabled: Code<Expr>) -> Code<Expr> {
    quote { if ${enabled} { ${amount} } else { 0 } }
}
"#;

fn setup(body: &str) -> (DriverDataBase, File, String) {
    let source = format!(
        "{SUPPORT}\nimpl Generate for Generator {{\nconst fn generate() -> Code<Item> {{\n{body}\n}}\n}}\npub mod result with (Generator)"
    );
    let (_, errors) = parser::parse_source_file(&source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///scoped-receiver-arms.fe").unwrap(),
        source.clone(),
    );
    (db, file, source)
}

#[test]
fn scoped_receiver_arms_keep_binders_across_append_and_installation() {
    let (mut db, file, source) = setup(
        r#"
let label = ident_of([120])
let bound: Code<RecvArms> = bind_param(label, |outer| {
    bind_param(label, |inner| {
        let answer = read_value(outer.value(), inner.value())
        quote recv_arms {
            Read { amount: ${outer.pattern()}, enabled: ${inner.pattern()} } -> u256 {
                let x: u256 = 10
                ${answer} + x
            }
        }
    })
})
let other = quote recv_arms { Other {} -> u256 { 0 } }
let left = append(other, quote recv_arms { ${..bound} })
let right = append(bound, other)
quote {
    pub contract Left { recv messages::Api { ${..left} } }
    pub contract Right { recv messages::Api { ${..right} } }
}
"#,
    );
    assert!(prepare_file(&mut db, file).unwrap_or_else(|err| panic!("{}", err.located(&db))));
    let top = db.top_mod(file);
    let ingot = top.ingot(&db);
    let hir = db.run_on_ingot(ingot);
    assert!(!hir.has_errors(&db), "{}", hir.format_diags(&db));

    let contracts = top.all_contracts(&db);
    assert_eq!(contracts.len(), 2);
    let mut identities = std::collections::HashSet::new();
    for (name, bound_index, selectors) in [("Left", 1, [2, 1]), ("Right", 0, [1, 2])] {
        let contract = contracts
            .iter()
            .copied()
            .find(|contract| contract.name(&db).unwrap().data(&db) == name)
            .unwrap();
        let abi = resolve_lib_type_path(&db, contract.scope(), "std::abi::Sol").unwrap();
        let recv = contract.recv(&db, 0).unwrap();
        let arms: Vec<_> = recv.arms(&db).collect();
        assert_eq!(arms.len(), selectors.len());
        for (arm, selector) in arms.iter().zip(selectors) {
            assert_eq!(arm.abi_info(&db, abi).selector_value, Some(selector));
        }
        let arm = arms[bound_index].arm(&db).unwrap();
        let span = contract
            .span()
            .recv(0)
            .arms()
            .arm(bound_index)
            .resolve(&db)
            .unwrap();
        assert_eq!(span.file, file);
        let arm_source = &source[usize::from(span.range.start())..usize::from(span.range.end())];
        assert!(
            arm_source
                .starts_with("Read { amount: ${outer.pattern()}, enabled: ${inner.pattern()} }"),
            "{arm_source}"
        );

        let Partial::Present(Pat::Record(_, fields)) = arm.pat.data(&db, arm.body) else {
            panic!("expected a record receiver pattern");
        };
        let (diagnostics, typed) =
            check_contract_recv_arm_body(&db, contract, 0, bound_index as u32);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(fields.len(), 2);
        for field in fields {
            let Partial::Present(Pat::Path(Partial::Present(path), _)) =
                field.pat.data(&db, arm.body)
            else {
                panic!("expected a receiver parameter");
            };
            let ident = path.as_ident(&db).unwrap();
            assert_eq!(ident.data(&db), "x");
            assert_ne!(ident, IdentId::new(&db, "x".to_owned()));
            assert!(identities.insert(ident));
            let param = typed.pat_binding(field.pat).unwrap();
            let uses: Vec<_> = arm.body.exprs(&db).iter().filter(|(_, expr)| {
                matches!(expr, Partial::Present(Expr::Path(Partial::Present(path))) if path.as_ident(&db) == Some(ident))
            }).collect();
            assert_eq!(uses.len(), 1);
            assert_eq!(typed.expr_prop(&db, uses[0].0).binding, Some(param));
        }
    }
}

fn assert_refused(body: &str, message: &str) {
    let (mut db, file, _) = setup(body);
    let err = prepare_file(&mut db, file).expect_err("invalid binding must prevent publication");
    let report = err.located(&db);
    assert!(report.contains(message), "{report}");
    assert!(db.top_mod(file).all_contracts(&db).is_empty());
}

#[test]
fn scoped_receiver_arms_reject_capture_by_a_sibling_arm() {
    assert_refused(
        r#"
let arms: Code<RecvArms> = bind_param(ident_of([120]), |binding| {
    let first = quote recv_arms {
        Read { amount: ${binding.pattern()}, enabled: _ } -> u256 { 0 }
    }
    let second = quote recv_arms { Other {} -> u256 { ${binding.value()} } }
    append(first, second)
})
quote { pub contract Reader { recv messages::Api { ${..arms} } } }
"#,
        "may only be used in that receiver arm",
    );
}

#[test]
fn scoped_receiver_arms_reject_escape_without_a_pattern() {
    assert_refused(
        r#"
let arms: Code<RecvArms> = bind_param(ident_of([120]), |binding| {
    quote recv_arms { Other {} -> u256 { ${binding.value()} } }
})
quote { pub contract Reader { recv messages::Api { ${..arms} } } }
"#,
        "exactly one declaring receiver pattern",
    );
}
