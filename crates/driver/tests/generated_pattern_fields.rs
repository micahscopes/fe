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
        Url::parse("file:///generated_pattern_fields.fe").unwrap(),
        source.into(),
    );
    (db, file)
}

#[test]
fn generated_pattern_fields_select_checked_labels() {
    let source = r#"
use core::meta::{Code, Generate, Item, Pat, PatFields, append, empty, ident_of}
pub struct Provider {}

impl Generate for Provider {
    const fn generate() -> Code<Item> {
        let a = ident_of([97])
        let b = ident_of([98])
        let seven: Code<Pat> = quote { 7 }
        let wildcard: Code<Pat> = quote { _ }
        let first = quote pat_fields { ${a}: ${seven} }
        let second = quote pat_fields { ${b}: _, }
        let fields = append(empty<PatFields>(), append(first, second))
        let arm_fields = quote pat_fields { ${a}: ${wildcard}, ${b}: _ }
        quote {
            pub struct Pair { pub a: u8, pub b: u8, pub ignored: bool }
            pub const fn select(_ p: Pair) -> u8 {
                match p {
                    Pair { ${..fields}, .. } => 11,
                    _ => 0,
                }
            }

            pub msg PairMsg {
                #[selector = 1]
                Check { a: u8, b: u8 } -> u8,
            }
            pub contract CheckPair {
                recv PairMsg {
                    PairMsg::Check { ${..arm_fields} } -> u8 { 11 }
                }
            }
        }
    }
}
pub mod made with (Provider)
pub const fn answer() -> u8 {
    made::select(made::Pair { a: 7, b: 9, ignored: false }) +
    made::select(made::Pair { a: 9, b: 7, ignored: true })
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
    assert_eq!(value.pretty_print(&db), "11");
}

#[test]
fn rejects_wrong_record_pattern_list_in_unused_helper() {
    let source = r#"
use core::meta::{Code, Fields, Item, empty}
pub struct Pair { pub a: u8 }

const fn unused() -> Code<Item> {
    let bad = empty<Fields>()
    quote {
        pub fn f(_ p: Pair) {
            match p { Pair { ${..bad} } => (), }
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
    assert!(error.message.contains("Code<PatFields>"), "{error:?}");
    let primary = error.first_span().unwrap();
    assert_eq!(primary.file, file);
    let syntax = &source[usize::from(primary.range.start())..usize::from(primary.range.end())];
    assert_eq!(syntax, "bad");
}
