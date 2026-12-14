use common::{
    InputDb,
    diagnostics::Severity,
    ingot::Stage,
    stdlib::{HasBuiltinCore, HasBuiltinStd},
};
use fe_driver::{DriverDataBase, generation::prepare_file};
use hir::analysis::{
    semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
    ty::ty_check::BodyOwner,
};
use url::Url;

const OPENING_EXAMPLE: &str = r#"use core::meta::{Code, Generate, Item}

pub struct Arithmetic {}

impl Generate for Arithmetic {
    const fn generate() -> Code<Item> {
        quote {
            pub const LIMIT: u256 = 7
            pub const fn twice(_ x: u256) -> u256 { x * 2 }
        }
    }
}

pub mod numbers with (Arithmetic)

pub const fn answer() -> u256 {
    numbers::twice(numbers::LIMIT)
}
"#;

#[test]
fn module_publishes_once() {
    let (_, errors) = parser::parse_source_file(OPENING_EXAMPLE, parser::RecoveryMode::Recover);
    assert!(errors.is_empty(), "{errors:?}");

    let mut db = DriverDataBase::default();
    db.initialize_builtin_core();
    db.initialize_builtin_std();
    let file = db.workspace().update(
        &mut db,
        Url::parse("file:///generated-module-test/opening.fe").unwrap(),
        OPENING_EXAMPLE.into(),
    );
    let prepared =
        prepare_file(&mut db, file).unwrap_or_else(|error| panic!("{}", error.located(&db)));
    assert!(prepared);

    for (stage, expected) in [
        (Stage::InterfaceInput, 0),
        (Stage::ClosedInterface, 1),
        (Stage::Prepared, 1),
    ] {
        let top = db.top_mod_in(file, stage);
        let published = top.all_funcs(&db).into_iter().filter(|func| {
            func.name(&db)
                .to_opt()
                .is_some_and(|name| name.data(&db) == "twice")
        });
        assert_eq!(published.count(), expected, "{stage:?}");
    }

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
        db.format_complete_diagnostics(&semantic),
    );

    let answer = top
        .all_funcs(&db)
        .iter()
        .copied()
        .find(|func| {
            func.name(&db)
                .to_opt()
                .is_some_and(|name| name.data(&db) == "answer")
        })
        .unwrap();
    let owner = BodyOwner::Func(answer, None);
    let outcome = eval_body_owner_const_with_args(
        &db,
        owner,
        GenericSubst::for_body_owner(&db, owner, Vec::new()),
        Vec::new(),
    )
    .outcome;
    let EvalOutcome::Ready(value) = outcome else {
        panic!("failed to evaluate answer: {outcome:?}");
    };
    assert_eq!(value.pretty_print(&db), "14");
}
