use common::ingot::Stage;

use super::{GoalSatisfiability, PendingTraitRead, TraitSolveCx, is_goal_satisfiable};
use crate::{
    analysis::ty::{
        fold::TyFoldable,
        trait_def::TraitInstId,
        ty_def::{Kind, TyBase, TyData, TyId, TyVarSort},
        unify::UnificationTable,
    },
    test_db::HirAnalysisTestDb,
};

#[test]
fn nested_open_inputs_wait_until_unification_settles_them() {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(
        "open-impl-inputs.fe".into(),
        r#"
pub struct Provider {}
pub mod numbers with (Provider)
pub trait From<T> {}
pub trait Flag {}
pub struct Wrap<T> { pub value: T }
impl From<u8> for u256 {}
"#,
    );
    let module = db.top_mod_in(file, Stage::InterfaceInput);
    let scope = module.scope();
    let solve = TraitSolveCx::new(&db, scope);
    let traits = module.all_traits(&db);
    let declared_trait = |wanted| {
        traits
            .iter()
            .copied()
            .find(|trait_| {
                trait_
                    .name(&db)
                    .to_opt()
                    .is_some_and(|name| name.data(&db) == wanted)
            })
            .unwrap_or_else(|| panic!("missing authored trait {wanted}"))
    };
    let from = declared_trait("From");
    let flag = declared_trait("Flag");
    let wrap = module
        .all_structs(&db)
        .iter()
        .find(|item| {
            item.name(&db)
                .to_opt()
                .is_some_and(|name| name.data(&db) == "Wrap")
        })
        .copied()
        .unwrap();
    let wrap = TyId::new(&db, TyData::TyBase(TyBase::Adt(wrap.as_adt(&db))));
    let mut table = UnificationTable::new(&db);
    let input = table.new_var(TyVarSort::General, &Kind::Star);
    let from_goal = TraitInstId::new_simple(&db, from, vec![TyId::u256(&db), input]);
    let flag_goal = TraitInstId::new_simple(&db, flag, vec![TyId::app(&db, wrap, input)]);

    for goal in [from_goal, flag_goal] {
        let result = is_goal_satisfiable(&db, solve, goal);
        assert!(
            matches!(
                result,
                GoalSatisfiability::PendingProvider(PendingTraitRead::Module(read))
                    if read.candidate(&db).is_none()
            ),
            "{result:?}"
        );
    }

    table.unify(input, TyId::u8(&db)).unwrap();
    assert!(is_goal_satisfiable(&db, solve, from_goal.fold_with(&db, &mut table)).is_satisfied());
    assert!(matches!(
        is_goal_satisfiable(&db, solve, flag_goal.fold_with(&db, &mut table)),
        GoalSatisfiability::UnSat(_)
    ));
}
