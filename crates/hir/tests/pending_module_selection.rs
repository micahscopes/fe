use common::ingot::Stage;
use fe_hir::{
    analysis::ty::{
        corelib::{resolve_lib_trait_path, resolve_lib_type_path},
        trait_def::TraitInstId,
        trait_resolution::{
            GoalSatisfiability, PendingTraitRead, TraitSolveCx, is_goal_satisfiable,
        },
    },
    test_db::HirAnalysisTestDb,
};

#[test]
fn authored_conditional_impl_keeps_its_pending_bound() {
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone(
        "conditionally-implemented.fe".into(),
        r#"
pub trait Flag { type Out }
pub struct Host {}
pub struct Other {}
pub struct Provider {}
pub mod source with (Provider)

impl Flag for Host where Host: source::Marker { type Out = u8 }
impl Flag for Other { type Out = u256 }
"#,
    );
    let module = db.top_mod_in(file, Stage::InterfaceInput);
    let scope = module.scope();
    let solve = TraitSolveCx::new(&db, scope);
    let flag = resolve_lib_trait_path(&db, scope, "Flag").unwrap();
    let host = resolve_lib_type_path(&db, scope, "Host").unwrap();
    let other = resolve_lib_type_path(&db, scope, "Other").unwrap();
    let host_goal = TraitInstId::new_simple(&db, flag, vec![host]);
    let other_goal = TraitInstId::new_simple(&db, flag, vec![other]);

    for _ in 0..2 {
        let result = is_goal_satisfiable(&db, solve, host_goal);
        assert!(
            matches!(
                result,
                GoalSatisfiability::PendingProvider(PendingTraitRead::Module(read))
                    if read.candidate(&db).is_some()
            ),
            "{result:?}"
        );
        assert!(is_goal_satisfiable(&db, solve, other_goal).is_satisfied());
    }
}
