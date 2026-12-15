use common::{
    InputDb,
    diagnostics::Severity,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::analysis::{
    semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
    ty::ty_check::BodyOwner,
};
use url::Url;

fn load(source: &str) -> (DriverDataBase, common::file::File) {
    let (_, errors) = parser::parse_source_file(source, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{errors:?}");
    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///generated_statements.fe").unwrap(),
        source.into(),
    );
    (db, file)
}

#[test]
fn generated_statement_lists_preserve_order_and_block_value() {
    let source = r#"
use core::meta::{Code, Generate, Item, Stmts, append, empty}

pub struct Provider {}

impl Generate for Provider {
    const fn generate() -> Code<Item> {
        let first = quote stmts {
            if true { return 12 }
        }
        let second = quote stmts {
            if true { return 99 }
        }
        let empty_stmts = empty<Stmts>()
        let ordered = quote stmts {
            ${..append(first, second)}
        }
        let check = quote stmts {
            let local: u8 = 3
            assert(local == 3)
        }
        let statements = append(empty_stmts, check)
        quote {
            pub const fn ordered() -> u8 {
                ${..ordered}
                41
            }

            pub const fn tail() -> u8 {
                ${..statements}
                ${..empty_stmts}
                73
            }

            pub const fn discard() {
                ${..empty_stmts}
            }
        }
    }
}

pub mod made with (Provider)
pub const fn answer() -> u8 {
    made::discard()
    made::ordered() + made::tail()
}
"#;
    let (mut db, file) = load(source);
    assert!(prepare_file(&mut db, file).unwrap_or_else(|error| panic!("{}", error.located(&db))));
    let top = db.top_mod(file);
    let ingot = top.ingot(&db);
    let diagnostics = db.run_on_ingot(ingot);
    assert!(
        !diagnostics.has_errors(&db),
        "{}",
        diagnostics.format_diags(&db)
    );
    let mir = db.mir_diagnostics_for_ingot(ingot);
    assert!(
        mir.iter().all(|diag| diag.severity != Severity::Error),
        "{}",
        db.format_complete_diagnostics(&mir),
    );

    let funcs = top.all_funcs(&db);
    let func = funcs
        .iter()
        .copied()
        .find(|func| {
            func.name(&db)
                .to_opt()
                .is_some_and(|name| name.data(&db) == "answer")
        })
        .unwrap();
    let owner = BodyOwner::Func(func, None);
    let result = eval_body_owner_const_with_args(
        &db,
        owner,
        GenericSubst::for_body_owner(&db, owner, Vec::new()),
        Vec::new(),
    );
    let EvalOutcome::Ready(value) = result.outcome else {
        panic!("answer did not evaluate: {:?}", result.outcome);
    };
    assert_eq!(value.pretty_print(&db), "85");
}

#[test]
fn rejects_wrong_statement_list_in_unused_helper() {
    let source = r#"
use core::meta::{Code, Fields, Item, empty}

const fn unused() -> Code<Item> {
    let bad = empty<Fields>()
    quote {
        pub const fn go() -> u8 {
            ${..bad}
            7
        }
    }
}
"#;
    let (mut db, file) = load(source);
    assert!(!prepare_file(&mut db, file).unwrap());
    let top = db.top_mod(file);
    let diagnostics: Vec<_> = hir::analysis::initialize_analysis_pass()
        .run_on_module(&db, top)
        .into_iter()
        .map(|diag| db.complete_diagnostic(diag.as_ref(), top.stage(&db)))
        .filter(|diag| diag.severity == Severity::Error)
        .collect();
    let [error] = diagnostics.as_slice() else {
        panic!("{}", db.format_complete_diagnostics(&diagnostics));
    };
    assert_eq!(error.error_code.to_string(), "19-0000");
    assert!(error.message.contains("Code<Stmts>"), "{error:?}");
    let primary = error.first_span().unwrap();
    assert_eq!(primary.file, file);
    let syntax = &source[usize::from(primary.range.start())..usize::from(primary.range.end())];
    assert_eq!(syntax, "bad");
}
