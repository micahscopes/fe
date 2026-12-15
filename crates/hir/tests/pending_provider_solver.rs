use common::{
    InputDb,
    generation::{FrozenGenerationRequest, RequestSite},
    indexmap::IndexMap,
    ingot::Stage,
};
use fe_hir::{
    analysis::{
        semantic::{
            CtfeError, EvalFailure, EvalOutcome, GenericSubst, SemConstScalar, SemConstValue,
            eval_body_owner_const,
        },
        ty::{
            corelib::{resolve_lib_func_path, resolve_lib_trait_path, resolve_lib_type_path},
            normalize::{normalize_ty, pending_provider_origin},
            trait_def::TraitInstId,
            trait_resolution::{
                GoalSatisfiability, PendingTraitRead, PredicateListId, TraitSolveCx, goal_holds,
                is_goal_satisfiable,
            },
            ty_check::BodyOwner,
            ty_def::TyId,
        },
    },
    hir_def::{IdentId, ItemKind, ModeMarker},
    test_db::{HirAnalysisTestDb, find_func},
};
use parser::ast::{self, prelude::*};

fn first_derive_header_range(
    db: &HirAnalysisTestDb,
    module: fe_hir::hir_def::TopLevelMod<'_>,
) -> parser::TextRange {
    let root = fe_hir::lower::parse_file_impl(db, module).root.clone();
    let root = ast::Root::cast(parser::SyntaxNode::new_root(root)).unwrap();
    root.items()
        .unwrap()
        .into_iter()
        .find_map(|item| match item.kind() {
            Some(ast::ItemKind::ImplTrait(impl_)) if impl_.derive_provider().is_some() => {
                Some(impl_.syntax().text_range())
            }
            _ => None,
        })
        .expect("derive header in source")
}

#[test]
fn pending_provider_does_not_collapse_to_default_or_competing_blanket() {
    let source = r#"
trait Defaulted {
    type Out = u256
}

trait BlanketTrait {
    type Out
}

struct Prov {}
struct Target {}
struct Other {}

impl Defaulted for Target with (Prov)

impl<T> BlanketTrait for T {
    type Out = bool
}
impl BlanketTrait for Target with (Prov)
"#;
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("pending-default-and-blanket.fe".into(), source);
    let input_mod = db.top_mod_in(file, Stage::InterfaceInput);
    let scope = input_mod.scope();
    let empty = PredicateListId::empty_list(&db);
    let solve_cx = TraitSolveCx::new(&db, scope);

    let defaulted_trait = resolve_lib_trait_path(&db, scope, "Defaulted").unwrap();
    let blanket_trait = resolve_lib_trait_path(&db, scope, "BlanketTrait").unwrap();
    let target_ty = resolve_lib_type_path(&db, scope, "Target").unwrap();
    let other_ty = resolve_lib_type_path(&db, scope, "Other").unwrap();
    let u256_ty = TyId::u256(&db);
    let bool_ty = TyId::bool(&db);
    let out_ident = IdentId::new(&db, "Out");

    let impl_defaulted = input_mod
        .all_impl_traits(&db)
        .iter()
        .copied()
        .find(|imp| imp.trait_def(&db) == Some(defaulted_trait))
        .unwrap();
    let impl_blanket_derive = input_mod
        .all_impl_traits(&db)
        .iter()
        .copied()
        .find(|imp| imp.trait_def(&db) == Some(blanket_trait) && imp.derive_provider(&db).is_some())
        .unwrap();

    // 1. Default associated type must NOT be materialized while interface is pending.
    let target_defaulted_inst = TraitInstId::new_simple(&db, defaulted_trait, vec![target_ty]);
    let defaulted_proj = TyId::assoc_ty(&db, target_defaulted_inst.trait_ref(&db), out_ident);
    assert_eq!(
        normalize_ty(&db, defaulted_proj, scope, empty),
        defaulted_proj,
        "pending projection must stay symbolic during ordinary normalization"
    );
    assert_eq!(
        pending_provider_origin(&db, scope, empty, defaulted_proj),
        Some(impl_defaulted),
        "pending_provider_origin must identify the pending derive header"
    );

    let mut eq_u256 = IndexMap::new();
    eq_u256.insert(
        fe_hir::analysis::ty::trait_def::AssocBinding::of(out_ident),
        u256_ty,
    );
    let defaulted_eq_goal = TraitInstId::new(
        &db,
        defaulted_trait,
        vec![target_ty],
        eq_u256.clone(),
        ModeMarker::None,
    );
    assert_eq!(
        is_goal_satisfiable(&db, solve_cx, defaulted_eq_goal),
        GoalSatisfiability::PendingProvider(PendingTraitRead::Derive(impl_defaulted))
    );
    assert!(!goal_holds(&db, solve_cx, defaulted_eq_goal));

    // 2. Competing viable blanket must NOT decide a goal with a pending derive header.
    let mut eq_bool = IndexMap::new();
    eq_bool.insert(
        fe_hir::analysis::ty::trait_def::AssocBinding::of(out_ident),
        bool_ty,
    );
    let target_blanket_goal = TraitInstId::new(
        &db,
        blanket_trait,
        vec![target_ty],
        eq_bool.clone(),
        ModeMarker::None,
    );
    assert_eq!(
        is_goal_satisfiable(&db, solve_cx, target_blanket_goal),
        GoalSatisfiability::PendingProvider(PendingTraitRead::Derive(impl_blanket_derive))
    );
    assert!(!goal_holds(&db, solve_cx, target_blanket_goal));

    let target_blanket_proj = TyId::assoc_ty(
        &db,
        TraitInstId::new_simple(&db, blanket_trait, vec![target_ty]).trait_ref(&db),
        out_ident,
    );
    assert_eq!(
        normalize_ty(&db, target_blanket_proj, scope, empty),
        target_blanket_proj,
        "competing blanket must not normalize pending Target::Out"
    );
    assert_eq!(
        pending_provider_origin(&db, scope, empty, target_blanket_proj),
        Some(impl_blanket_derive)
    );

    // 3. True mismatch on Other must still reject Defaulted and resolve BlanketTrait cleanly.
    let other_defaulted_goal = TraitInstId::new(
        &db,
        defaulted_trait,
        vec![other_ty],
        eq_u256,
        ModeMarker::None,
    );
    assert!(matches!(
        is_goal_satisfiable(&db, solve_cx, other_defaulted_goal),
        GoalSatisfiability::UnSat(_)
    ));

    let other_blanket_goal = TraitInstId::new(
        &db,
        blanket_trait,
        vec![other_ty],
        eq_bool,
        ModeMarker::None,
    );
    assert!(matches!(
        is_goal_satisfiable(&db, solve_cx, other_blanket_goal),
        GoalSatisfiability::Satisfied(_)
    ));
    let other_blanket_proj = TyId::assoc_ty(
        &db,
        TraitInstId::new_simple(&db, blanket_trait, vec![other_ty]).trait_ref(&db),
        out_ident,
    );
    assert_eq!(normalize_ty(&db, other_blanket_proj, scope, empty), bool_ty);
}

#[test]
fn dead_branch_pending_derive_rejects_and_allows_viable_blanket() {
    let source = r#"
trait Gate {}
trait Tr {
    type Out
}

struct Prov {}
struct Dead {}
struct Boxed<T> { inner: T }

impl<T> Tr for Boxed<T> {
    type Out = bool
}
impl<T: Gate> Tr for Boxed<T> with (Prov)

fn probe(_ x: Boxed<Dead>) {}
"#;
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("pending-dead-branch.fe".into(), source);
    let input_mod = db.top_mod_in(file, Stage::InterfaceInput);
    let scope = input_mod.scope();
    let empty = PredicateListId::empty_list(&db);
    let solve_cx = TraitSolveCx::new(&db, scope);

    let tr = resolve_lib_trait_path(&db, scope, "Tr").unwrap();
    let probe = find_func(&db, input_mod, "probe");
    let boxed_dead = probe.params(&db).next().unwrap().ty(&db);
    let bool_ty = TyId::bool(&db);
    let out_ident = IdentId::new(&db, "Out");

    let proj = TyId::assoc_ty(
        &db,
        TraitInstId::new_simple(&db, tr, vec![boxed_dead]).trait_ref(&db),
        out_ident,
    );
    assert_eq!(
        pending_provider_origin(&db, scope, empty, proj),
        None,
        "unsatisfied Gate bound must reject the pending derive branch"
    );
    assert_eq!(
        normalize_ty(&db, proj, scope, empty),
        bool_ty,
        "viable blanket impl must resolve Boxed<Dead>::Out when pending branch is dead"
    );

    let mut eq_bool = IndexMap::new();
    eq_bool.insert(
        fe_hir::analysis::ty::trait_def::AssocBinding::of(out_ident),
        bool_ty,
    );
    let goal = TraitInstId::new(&db, tr, vec![boxed_dead], eq_bool, ModeMarker::None);
    assert!(matches!(
        is_goal_satisfiable(&db, solve_cx, goal),
        GoalSatisfiability::Satisfied(_)
    ));
}

#[test]
fn callable_output_and_cyclic_projection_limits_stay_intact_beside_pending_derive() {
    let source = r#"
trait Loop {
    type Out
}
struct Cyc {}
impl Loop for Cyc {
    type Out = <Cyc as Loop>::Out
}

trait Pending {
    type Out
}
struct Prov {}
struct PendingTarget {}
impl Pending for PendingTarget with (Prov)

fn add_one(_ x: u256) -> u256 { x + 1 }
fn use_callable<F: Fn(u256) -> u256>(_ f: F) -> u256 { f(1) }
fn caller() -> u256 { use_callable(add_one) }
"#;
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("pending-callable-and-cycle.fe".into(), source);
    let input_mod = db.top_mod_in(file, Stage::InterfaceInput);
    let scope = input_mod.scope();
    let empty = PredicateListId::empty_list(&db);

    // 1. Written callable output binding resolves cleanly despite pending derive in module.
    let caller = resolve_lib_func_path(&db, scope, "caller").unwrap();
    let (diags, _) = fe_hir::analysis::ty::ty_check::check_func_body(&db, caller);
    assert!(
        diags.is_empty(),
        "callable resolution must stay clean: {diags:?}"
    );

    // 2. Cyclical projection hits TypeNormalizationLimit (never hangs, never misclassified as pending).
    let loop_trait = resolve_lib_trait_path(&db, scope, "Loop").unwrap();
    let cyc_ty = resolve_lib_type_path(&db, scope, "Cyc").unwrap();
    let out_ident = IdentId::new(&db, "Out");
    let cyc_proj = TyId::assoc_ty(
        &db,
        TraitInstId::new_simple(&db, loop_trait, vec![cyc_ty]).trait_ref(&db),
        out_ident,
    );
    assert_eq!(pending_provider_origin(&db, scope, empty, cyc_proj), None);
    let normalized = normalize_ty(&db, cyc_proj, scope, empty);
    assert!(
        normalized.has_invalid(&db),
        "cyclic projection must hit normalization limit, got {}",
        normalized.pretty_print(&db)
    );
}

#[test]
fn stage_transitions_guard_pending_reads_and_never_fallback_to_trait_const_default() {
    let source = r#"use core::meta::{Code, Item, field_count, type_of}

trait Prop {
    type Rep
    const TAG: u256 = 99
}

struct Prov {}
struct Pair { a: u256, b: u256 }
struct Target {}

const fn make_interface() -> Code<Item> {
    quote {
        type Rep = Pair
    }
}

const fn make_body() -> Code<Item> {
    quote {
        const TAG: u256 = 42
    }
}

impl Prop for Target with (Prov)

const fn read_rep_fields() -> usize {
    field_count(type_of<<Target as Prop>::Rep>())
}

const fn read_tag() -> u256 {
    <Target as Prop>::TAG
}
"#;
    let mut db = HirAnalysisTestDb::default();
    let file = db.new_stand_alone("pending-stage-transitions.fe".into(), source);
    let url = file.url(&db).unwrap();

    // Stage 0 / InterfaceInput:
    // - Reflection on Target::Rep returns CtfeError::PendingProvider pointing at `impl Prop for Target`.
    // - Reading Target::TAG returns CtfeError::DeclaredOnly (MUST NOT fall back to default 99).
    let input_mod = db.top_mod_in(file, Stage::InterfaceInput);
    let impl_prop = input_mod.all_impl_traits(&db)[0];
    let header_range = first_derive_header_range(&db, input_mod);

    let read_fields_owner = BodyOwner::Func(find_func(&db, input_mod, "read_rep_fields"), None);
    let outcome = eval_body_owner_const(
        &db,
        read_fields_owner,
        GenericSubst::for_body_owner(&db, read_fields_owner, vec![]),
    )
    .outcome;
    assert!(
        matches!(
            outcome,
            EvalOutcome::Failed(EvalFailure::Ctfe(CtfeError::PendingProvider { request, .. }))
            if request == impl_prop
        ),
        "expected PendingProvider for reflection on pending projection, got {outcome:?}"
    );

    let read_tag_owner = BodyOwner::Func(find_func(&db, input_mod, "read_tag"), None);
    let tag_outcome = eval_body_owner_const(
        &db,
        read_tag_owner,
        GenericSubst::for_body_owner(&db, read_tag_owner, vec![]),
    )
    .outcome;
    assert!(
        matches!(
            tag_outcome,
            EvalOutcome::Failed(EvalFailure::Ctfe(CtfeError::DeclaredOnly { request, .. }))
            if request == impl_prop
        ),
        "expected DeclaredOnly (not default 99) for pending body const, got {tag_outcome:?}"
    );

    // Stage 1 -> ClosedInterface: install interface (`type Rep = Pair`).
    let iface_owner = BodyOwner::Func(find_func(&db, input_mod, "make_interface"), None);
    let EvalOutcome::Ready(iface_val) = eval_body_owner_const(
        &db,
        iface_owner,
        GenericSubst::for_body_owner(&db, iface_owner, vec![]),
    )
    .outcome
    else {
        panic!("make_interface failed");
    };
    let SemConstValue::ItemCode {
        code: iface_code, ..
    } = iface_val.value(&db)
    else {
        panic!("not item code");
    };
    let frozen_iface = iface_code.freeze(&db, Some(impl_prop.scope())).unwrap().0;
    drop((outcome, tag_outcome));
    db.generation_inputs().replace_files(
        &mut db,
        std::slice::from_ref(&url),
        &[FrozenGenerationRequest::with_interface(
            url.clone(),
            RequestSite::Header(header_range),
            frozen_iface.clone(),
        )],
    );

    // In ClosedInterface: reflection on Target::Rep now succeeds (= 2 fields),
    // while Target::TAG is STILL DeclaredOnly (body stage has not run yet).
    let closed_mod = db.top_mod_in(file, Stage::ClosedInterface);
    let closed_impl = closed_mod.all_impl_traits(&db)[0];
    let closed_fields_owner = BodyOwner::Func(find_func(&db, closed_mod, "read_rep_fields"), None);
    let closed_fields = eval_body_owner_const(
        &db,
        closed_fields_owner,
        GenericSubst::for_body_owner(&db, closed_fields_owner, vec![]),
    )
    .outcome;
    assert!(
        matches!(
            closed_fields,
            EvalOutcome::Ready(val)
                if matches!(val.value(&db), SemConstValue::Scalar { value: SemConstScalar::Int { value }, .. } if value.to_string() == "2")
        ),
        "ClosedInterface must reflect finished Target::Rep = Pair (2 fields), got {closed_fields:?}"
    );

    let closed_tag_owner = BodyOwner::Func(find_func(&db, closed_mod, "read_tag"), None);
    let closed_tag = eval_body_owner_const(
        &db,
        closed_tag_owner,
        GenericSubst::for_body_owner(&db, closed_tag_owner, vec![]),
    )
    .outcome;
    assert!(
        matches!(
            closed_tag,
            EvalOutcome::Failed(EvalFailure::Ctfe(CtfeError::DeclaredOnly { request, .. }))
            if request == closed_impl
        ),
        "ClosedInterface must still block unfinished body const read, got {closed_tag:?}"
    );

    // Stage 2 -> Prepared: install complete plan (`const TAG: u256 = 42`).
    let body_owner = BodyOwner::Func(find_func(&db, closed_mod, "make_body"), None);
    let EvalOutcome::Ready(body_val) = eval_body_owner_const(
        &db,
        body_owner,
        GenericSubst::for_body_owner(&db, body_owner, vec![]),
    )
    .outcome
    else {
        panic!("make_body failed");
    };
    let SemConstValue::ItemCode {
        code: body_code, ..
    } = body_val.value(&db)
    else {
        panic!("not item code");
    };
    let frozen_body = body_code.freeze(&db, Some(closed_impl.scope())).unwrap().0;
    drop((closed_fields, closed_tag));
    db.generation_inputs().replace_files(
        &mut db,
        std::slice::from_ref(&url),
        &[FrozenGenerationRequest::complete(
            url.clone(),
            RequestSite::Header(header_range),
            frozen_iface,
            frozen_body,
        )],
    );

    let (prepared_mod, _) = db.top_mod(file);
    db.assert_no_diags(prepared_mod);
    let prepared_tag_owner = BodyOwner::Func(find_func(&db, prepared_mod, "read_tag"), None);
    let prepared_tag = eval_body_owner_const(
        &db,
        prepared_tag_owner,
        GenericSubst::for_body_owner(&db, prepared_tag_owner, vec![]),
    )
    .outcome;
    assert!(
        matches!(
            prepared_tag,
            EvalOutcome::Ready(val)
                if matches!(val.value(&db), SemConstValue::Scalar { value: SemConstScalar::Int { value }, .. } if value.to_string() == "42")
        ),
        "Prepared stage must evaluate generated TAG = 42, got {prepared_tag:?}"
    );
    assert!(
        prepared_mod
            .children_non_nested(&db)
            .any(|item| matches!(item, ItemKind::ImplTrait(_)))
    );
}

#[test]
fn pending_provider_order_invariance_both_declaration_orders() {
    let cases = [
        r#"
trait Tr {
    type Out
}
struct Prov {}
struct Target {}

impl<T> Tr for T {
    type Out = bool
}
impl Tr for Target with (Prov)
"#,
        r#"
trait Tr {
    type Out
}
struct Prov {}
struct Target {}

impl Tr for Target with (Prov)
impl<T> Tr for T {
    type Out = bool
}
"#,
    ];

    for (idx, source) in cases.iter().enumerate() {
        let mut db = HirAnalysisTestDb::default();
        let file = db.new_stand_alone(format!("pending-order-{idx}.fe").into(), source);
        let input_mod = db.top_mod_in(file, Stage::InterfaceInput);
        let scope = input_mod.scope();
        let empty = PredicateListId::empty_list(&db);
        let solve_cx = TraitSolveCx::new(&db, scope);

        let tr = resolve_lib_trait_path(&db, scope, "Tr").unwrap();
        let target = resolve_lib_type_path(&db, scope, "Target").unwrap();
        let out_ident = IdentId::new(&db, "Out");
        let impl_derive = input_mod
            .all_impl_traits(&db)
            .iter()
            .copied()
            .find(|imp| imp.derive_provider(&db).is_some())
            .unwrap();

        let proj = TyId::assoc_ty(
            &db,
            TraitInstId::new_simple(&db, tr, vec![target]).trait_ref(&db),
            out_ident,
        );
        assert_eq!(
            normalize_ty(&db, proj, scope, empty),
            proj,
            "order {idx}: pending projection must stay symbolic"
        );
        assert_eq!(
            pending_provider_origin(&db, scope, empty, proj),
            Some(impl_derive),
            "order {idx}: pending origin must identify derive header"
        );

        for expected_ty in [TyId::bool(&db), TyId::u256(&db)] {
            let mut assoc = IndexMap::new();
            assoc.insert(
                fe_hir::analysis::ty::trait_def::AssocBinding::of(out_ident),
                expected_ty,
            );
            let goal = TraitInstId::new(&db, tr, vec![target], assoc, ModeMarker::None);
            assert_eq!(
                is_goal_satisfiable(&db, solve_cx, goal),
                GoalSatisfiability::PendingProvider(PendingTraitRead::Derive(impl_derive)),
                "order {idx}: goal with Out = {} must stay PendingProvider",
                expected_ty.pretty_print(&db)
            );
        }
    }
}

#[test]
fn deferred_header_recheck_rejects_pending_branch_when_mismatch_revealed_after_subgoal() {
    let cases = [
        r#"
trait Key {
    type K
}
trait Pair<A> {
    type Out
}
struct Prov {}
struct S {}
struct TagA {}
struct TagB {}

impl Key for S {
    type K = TagA
}
impl<T: Key> Pair<T::K> for T with (Prov)
impl<T> Pair<TagB> for T {
    type Out = u256
}
"#,
        r#"
trait Key {
    type K
}
trait Pair<A> {
    type Out
}
struct Prov {}
struct S {}
struct TagA {}
struct TagB {}

impl Key for S {
    type K = TagA
}
impl<T> Pair<TagB> for T {
    type Out = u256
}
impl<T: Key> Pair<T::K> for T with (Prov)
"#,
    ];

    for (idx, source) in cases.iter().enumerate() {
        let mut db = HirAnalysisTestDb::default();
        let file = db.new_stand_alone(format!("pending-deferred-recheck-{idx}.fe").into(), source);
        let input_mod = db.top_mod_in(file, Stage::InterfaceInput);
        let scope = input_mod.scope();
        let empty = PredicateListId::empty_list(&db);
        let solve_cx = TraitSolveCx::new(&db, scope);

        let pair = input_mod
            .all_traits(&db)
            .iter()
            .copied()
            .find(|tr| {
                tr.name(&db)
                    .to_opt()
                    .is_some_and(|ident| ident.data(&db) == "Pair")
            })
            .expect("Pair trait");
        let s_ty = resolve_lib_type_path(&db, scope, "S").unwrap();
        let tag_a = resolve_lib_type_path(&db, scope, "TagA").unwrap();
        let tag_b = resolve_lib_type_path(&db, scope, "TagB").unwrap();
        let u256_ty = TyId::u256(&db);
        let out_ident = IdentId::new(&db, "Out");
        let impl_derive = input_mod
            .all_impl_traits(&db)
            .iter()
            .copied()
            .find(|imp| imp.derive_provider(&db).is_some())
            .unwrap();

        // After solving `S: Key`, `S::K = TagA != TagB`, so the deferred header recheck
        // must reject the pending derive branch and let the decisive blanket win.
        let proj_b = TyId::assoc_ty(
            &db,
            TraitInstId::new_simple(&db, pair, vec![s_ty, tag_b]).trait_ref(&db),
            out_ident,
        );
        assert_eq!(
            pending_provider_origin(&db, scope, empty, proj_b),
            None,
            "order {idx}: subgoal-revealed mismatch must reject pending branch"
        );
        assert_eq!(
            normalize_ty(&db, proj_b, scope, empty),
            u256_ty,
            "order {idx}: decisive blanket must normalize Pair<TagB>::Out to u256"
        );

        let mut assoc = IndexMap::new();
        assoc.insert(
            fe_hir::analysis::ty::trait_def::AssocBinding::of(out_ident),
            u256_ty,
        );
        let goal_b = TraitInstId::new(
            &db,
            pair,
            vec![s_ty, tag_b],
            assoc.clone(),
            ModeMarker::None,
        );
        assert!(
            matches!(
                is_goal_satisfiable(&db, solve_cx, goal_b),
                GoalSatisfiability::Satisfied(_)
            ),
            "order {idx}: Pair<TagB, Out = u256> must be Satisfied after rejecting mismatched pending header"
        );

        // For TagA, `S::K = TagA == TagA`, so the deferred recheck passes and the pending
        // derive branch remains PendingProvider.
        let proj_a = TyId::assoc_ty(
            &db,
            TraitInstId::new_simple(&db, pair, vec![s_ty, tag_a]).trait_ref(&db),
            out_ident,
        );
        assert_eq!(
            pending_provider_origin(&db, scope, empty, proj_a),
            Some(impl_derive),
            "order {idx}: matching deferred header must keep PendingProvider origin"
        );
        let goal_a = TraitInstId::new(&db, pair, vec![s_ty, tag_a], assoc, ModeMarker::None);
        assert_eq!(
            is_goal_satisfiable(&db, solve_cx, goal_a),
            GoalSatisfiability::PendingProvider(PendingTraitRead::Derive(impl_derive)),
            "order {idx}: Pair<TagA, Out = u256> must remain PendingProvider"
        );
    }
}

#[test]
fn converging_candidate_states_preserve_pending_vs_decisive_and_origin() {
    let cases = [
        r#"
trait Gate {}
trait Core {
    type Out
}
struct Prov {}
struct Target {}

impl Gate for Target {}
impl<T: Gate> Core for T {
    type Out = bool
}
impl Core for Target with (Prov)
    where Target: Gate
"#,
        r#"
trait Gate {}
trait Core {
    type Out
}
struct Prov {}
struct Target {}

impl Gate for Target {}
impl Core for Target with (Prov)
    where Target: Gate
impl<T: Gate> Core for T {
    type Out = bool
}
"#,
    ];

    for (idx, source) in cases.iter().enumerate() {
        let mut db = HirAnalysisTestDb::default();
        let file = db.new_stand_alone(format!("pending-converging-{idx}.fe").into(), source);
        let input_mod = db.top_mod_in(file, Stage::InterfaceInput);
        let scope = input_mod.scope();
        let empty = PredicateListId::empty_list(&db);
        let solve_cx = TraitSolveCx::new(&db, scope);

        let core_trait = resolve_lib_trait_path(&db, scope, "Core").unwrap();
        let target = resolve_lib_type_path(&db, scope, "Target").unwrap();
        let out_ident = IdentId::new(&db, "Out");
        let impl_derive = input_mod
            .all_impl_traits(&db)
            .iter()
            .copied()
            .find(|imp| imp.derive_provider(&db).is_some())
            .unwrap();

        let proj = TyId::assoc_ty(
            &db,
            TraitInstId::new_simple(&db, core_trait, vec![target]).trait_ref(&db),
            out_ident,
        );
        assert_eq!(
            normalize_ty(&db, proj, scope, empty),
            proj,
            "order {idx}: converging decisive and pending candidates must not collapse to bool"
        );
        assert_eq!(
            pending_provider_origin(&db, scope, empty, proj),
            Some(impl_derive),
            "order {idx}: converging candidates must preserve pending_origin"
        );

        // Both matching (Out = bool) and mismatching (Out = u256) against the decisive
        // branch must stay PendingProvider because the pending branch is viable.
        for expected_ty in [TyId::bool(&db), TyId::u256(&db)] {
            let mut assoc = IndexMap::new();
            assoc.insert(
                fe_hir::analysis::ty::trait_def::AssocBinding::of(out_ident),
                expected_ty,
            );
            let goal = TraitInstId::new(&db, core_trait, vec![target], assoc, ModeMarker::None);
            assert_eq!(
                is_goal_satisfiable(&db, solve_cx, goal),
                GoalSatisfiability::PendingProvider(PendingTraitRead::Derive(impl_derive)),
                "order {idx}: converging state for Out = {} must stay PendingProvider",
                expected_ty.pretty_print(&db)
            );
        }
    }
}
