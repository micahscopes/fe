use crate::{
    analysis::place::{Place, is_grant_place_expr, is_pointer_place_expr},
    hir_def::{
        Body, Const, Contract, Expr, ExprId, Func, IdentId, ItemKind, Mod, ModeMarker, Partial,
        Pat, PatId, Stmt, StmtId, TypeId as HirTypeId, scope_graph::ScopeId,
    },
    span::DynLazySpan,
};

use crate::hir_def::CallableDef;
use crate::hir_def::params::{FuncParam, FuncParamMode};
use common::indexmap::IndexMap;
use cranelift_entity::{PrimaryMap, SecondaryMap};
use num_bigint::BigInt;
use rustc_hash::{FxHashMap, FxHashSet};
use salsa::SalsaValue;
use std::collections::BTreeMap;
use thin_vec::ThinVec;

use super::effect_env as keyed_effect_env;
use super::owner::BodyOwner;
use super::{
    BodyPathSite, BuiltinOp, Callable, ConstIntrinsicKind, ConstRef, PathFormedTypes,
    SemanticExprLowering, SumShapeOp, TyChecker, TypedBody, TypedBodyTables, ValuePathRef,
    callable::EffectProviderSpecialization, const_requirements::PathRequirements,
    stmt::ForLoopPlan, written_type_bounds,
};
use crate::analysis::ty::pattern_ir::{
    PatternAnalysisStatus, PatternStore, ValidatedPat, ValidatedPatId,
};
use crate::analysis::{
    HirAnalysisDb,
    semantic::consts::int_const,
    ty::{
        closure::closure_effect_requirements,
        const_ty::{
            CallableInputOrigin, ConstTyData, const_body_assumptions, const_ty_from_sem_const,
        },
        corelib::resolve_lib_type_path,
        drop_glue::implements_drop,
        effects::{
            EffectForwarder, EffectKeyKind,
            elaborate::{build_pattern_from_requirement_decl, seed_forwarder_from_requirement},
            model::EffectRequirementDecl,
            rows::{RowComponent, RowComponentRequirement, expand_rows},
        },
        evidence::prove_reporting,
        fold::{TyFoldable, TyFolder},
        normalize::normalize_ty,
        provider::AddressSpace,
        shape::Shape,
        trait_def::TraitInstId,
        trait_resolution::{
            PredicateListId, TraitSolveCx, constraint::collect_func_effect_provider_constraints,
        },
        ty_def::{
            BorrowKind, ClosureDef, ClosureTy, InvalidCause, StringFallback, TyData, TyId,
            TyVarSort,
        },
        ty_lower::lower_hir_ty,
        unify::UnificationTable,
    },
};
use crate::core::semantic::{
    EffectEnvView, EffectRequirement, EffectRequirementKey, ProviderBinding,
    ResolvedEffectBindingInfo, row_effect_provider,
};

/// The assumptions `func`'s body is checked under at `mode`, before a
/// closure in the body adds its own: its declared bounds
/// (`func_declared_bounds`) extended with what they imply.
pub(crate) fn func_signature<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
    mode: Option<BorrowKind>,
) -> PredicateListId<'db> {
    func_declared_bounds(db, func, mode).extend_all_bounds(db)
}

/// The bounds `func`'s body declares at `mode`: its own and its parent's,
/// with a trait method's `Self: Trait`, and those its trait-keyed effects and
/// their rows' components put on their providers. A call proves these for
/// the instance of `func` it makes; the instance proves what they imply.
#[salsa::tracked(returns(copy))]
pub(crate) fn func_declared_bounds<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
    mode: Option<BorrowKind>,
) -> PredicateListId<'db> {
    let base = crate::semantic::func_body_assumptions(db, func).at_mode(db, mode);
    let mut preds = base.list(db).to_vec();
    preds.extend(collect_func_effect_provider_constraints(db, func));
    if let Some(body) = func.body(db) {
        preds.extend(
            func_row_components(db, func, mode)
                .iter()
                .filter_map(|component| {
                    let trait_inst = component.requirement.key.key_trait()?;
                    let provider =
                        row_effect_provider(db, body.scope(), None, &component.requirement);
                    Some(super::super::instantiate_trait_self(
                        db,
                        trait_inst,
                        provider.provider_ty,
                    ))
                }),
        );
    }
    PredicateListId::new(db, preds)
}

/// The components of `func`'s rows its body binds at `mode`, numbered after
/// its declared effects. A row that stays abstract may expand in an instance
/// and renumber the components after it, so components are only bound when
/// every row expands.
#[salsa::tracked(returns(ref))]
pub(crate) fn func_row_components<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
    mode: Option<BorrowKind>,
) -> Vec<RowComponentRequirement<'db>> {
    let rows = expand_rows(
        db,
        func.effect_requirements(db, mode),
        func.scope(),
        crate::semantic::func_body_assumptions(db, func)
            .at_mode(db, mode)
            .extend_all_bounds(db),
    );
    if rows.abstract_rows.is_empty()
        && rows
            .components
            .iter()
            .all(|component| component.requirement.key.key_row().is_none())
    {
        rows.components
    } else {
        Vec::new()
    }
}

pub(crate) struct TyCheckEnv<'db> {
    pub(super) pending_dependency: Option<String>,
    db: &'db dyn HirAnalysisDb,
    owner: BodyOwner<'db>,
    owner_scope: ScopeId<'db>,
    body: Body<'db>,

    pat_ty: SecondaryMap<PatId, Option<TyId<'db>>>,
    expr_ty: SecondaryMap<ExprId, Option<ExprProp<'db>>>,
    rejected_exprs: FxHashSet<ExprId>,
    const_refs: SecondaryMap<ExprId, Option<ConstRef<'db>>>,
    value_path_refs: SecondaryMap<ExprId, Option<ValuePathRef<'db>>>,
    type_construct_lowerings: BTreeMap<ExprId, super::TypeConstructLowering<'db>>,
    callables: SecondaryMap<ExprId, Option<Callable<'db>>>,
    diagnostic_callables: BTreeMap<ExprId, Callable<'db>>,
    semantic_expr_lowering: BTreeMap<ExprId, SemanticExprLowering<'db>>,
    record_init_lowering: SecondaryMap<ExprId, Option<super::RecordInitLowering<'db>>>,
    closure_infos: SecondaryMap<ExprId, Option<ClosureInfo<'db>>>,
    resolved_field_index: SecondaryMap<ExprId, Option<u16>>,

    pub(super) scheduler: super::scheduler::WorklistScheduler<'db>,

    effect_env: keyed_effect_env::EffectEnv<'db>,
    effect_bounds: ThinVec<TraitInstId<'db>>,
    base_assumptions: PredicateListId<'db>,
    /// The assumptions the body's owner declares, before a closure in the
    /// body adds its own: what an instance receives proofs of.
    signature: PredicateListId<'db>,
    assumptions: PredicateListId<'db>,
    var_env: Vec<BlockEnv<'db>>,
    var_nodes: Vec<VarNode<'db>>,
    current_var_node: VarNodeId,
    scope_override: Option<(VarNodeId, ScopeId<'db>)>,
    effect_frame_nodes: Vec<keyed_effect_env::EffectFrameNode<'db>>,
    lexical_sites: Vec<LexicalSite<'db>>,
    /// The index of the block each binding is registered in, which tells
    /// whether a closure body's use of it is a capture.
    binding_block_idx: FxHashMap<LocalBinding<'db>, usize>,
    /// The closures whose bodies are being checked, innermost last.
    closure_stack: Vec<ActiveClosure<'db>>,
    closure_boundaries: FxHashMap<ClosureDef<'db>, usize>,
    closure_parents: FxHashMap<ClosureDef<'db>, Option<ClosureDef<'db>>>,
    closure_expectations: FxHashMap<ExprId, ClosureExpectation<'db>>,
    /// Accesses closures capture whose types were not yet known, with the
    /// path that captures each, to check once types are known.
    access_captures: Vec<(ExprId, LocalBinding<'db>, TyId<'db>)>,
    /// The rows of the closures checked so far.
    closure_effects: FxHashMap<ExprId, Vec<ResolvedEffectBindingInfo<'db>>>,
    /// The effect environments of the closures checked so far, where their
    /// deferred calls resolve.
    closure_envs: FxHashMap<ExprId, keyed_effect_env::EffectEnv<'db>>,
    /// Active resumed closure region, if resolving deferred work for a closed
    /// closure. `CallRegion::Arguments` discovers captures without widening
    /// the sealed effect row.
    resumed_region: Option<(CallRegion<'db>, keyed_effect_env::EffectEnv<'db>)>,
    /// Instantiated parameters of the call whose argument is currently being
    /// elaborated (Review-9 P1 #2 hook for capture-operand resolution).
    active_call_params: Option<(ExprId, Vec<super::callable::CallParam<'db>>)>,
    /// The components of the rows a function's effects name, when its view
    /// expands every row: the body uses them as its own effects.
    row_components: Vec<ResolvedEffectBindingInfo<'db>>,
    pending_vars: FxHashMap<IdentId<'db>, LocalBinding<'db>>,
    loop_stack: Vec<StmtId>,
    /// The loops a `break` leaves.
    broken_loops: FxHashSet<StmtId>,
    expr_stack: Vec<ExprId>,

    /// Param bindings for transfer to TypedBody
    param_bindings: Vec<LocalBinding<'db>>,
    /// The inputs a call passes the body: each parameter, or each part of a
    /// product parameter.
    input_bindings: Vec<LocalBinding<'db>>,
    /// The shapes of the product parameters, by index.
    param_products: Vec<(ParamSite<'db>, usize, Shape<'db>)>,
    /// The opaque parts of products that destructured parameters bind whole,
    /// by the name's pattern.
    transport_parts: Vec<(PatId, Shape<'db>)>,
    /// Pat bindings for transfer to TypedBody
    pat_bindings: SecondaryMap<PatId, Option<LocalBinding<'db>>>,
    local_borrow_providers: SecondaryMap<PatId, Option<AddressSpace>>,
    /// Binding capture mode for local variables (keyed by the pattern that introduces them)
    pat_binding_modes: SecondaryMap<PatId, Option<PatBindingMode>>,
    pattern_store: PatternStore<'db>,
    pattern_status: SecondaryMap<PatId, PatternAnalysisStatus>,

    /// Resolved effect arguments at call sites, keyed by the call expression.
    call_effect_args: SecondaryMap<ExprId, Option<Vec<super::ResolvedEffectArg<'db>>>>,

    /// Expressions granting accesses that were used as accesses: bound by a
    /// pattern, passed to a view or `mut` parameter, used as a receiver or
    /// place base, or yielded. Any other use of `ref p`, `mut p` or a tuple or
    /// sum shape is a value use, which is an error.
    consumed_accesses: FxHashSet<ExprId>,
    /// The places a pattern is matched against, which bind each component
    /// where it lies.
    matched_places: FxHashSet<ExprId>,
    /// The matched places whose patterns have no `ref` or `mut` binding.
    inspected_places: FxHashSet<ExprId>,
    /// Index expressions naming an entry of a collection whose elements are
    /// places (`core::ops::StateIndex`).
    place_entries: FxHashSet<ExprId>,
    /// The expressions of type `!` typed as their context's type.
    never_coercions: FxHashSet<ExprId>,
    /// The tuples that are unsafe splits (`check_unsafe_split`).
    unsafe_splits: FxHashSet<ExprId>,
    /// The tuples passed to product parameters, a part each.
    product_args: FxHashSet<ExprId>,
    /// The calls `f(..)` of callable values, whose callee is the receiver.
    value_calls: FxHashSet<ExprId>,
    /// The operators on primitive operands, by their built-in operation.
    builtin_ops: FxHashMap<ExprId, BuiltinOp>,
    /// The compound assignments that assign their operator method's result
    /// (`x = x.wrapping_add(y)`) rather than call an `*Assign` method.
    operator_assigns: FxHashSet<ExprId>,
    rejected_effect_calls: FxHashSet<PendingEffectsTarget>,
    covered_providers: FxHashSet<ExprId>,
    /// The part of a projection's return shape each yield site grants.
    yield_shapes: SecondaryMap<ExprId, Option<Shape<'db>>>,

    /// The Collection protocol plan of each for loop, keyed by its statement.
    for_loop_plans: SecondaryMap<StmtId, Option<ForLoopPlan<'db>>>,

    /// The constrained type applications that resolving the body's paths
    /// passed through, each with the span of the expression or pattern whose
    /// path it is.
    path_applications: Vec<(DynLazySpan<'db>, TyId<'db>)>,
    path_formed_types: FxHashMap<BodyPathSite<'db>, PathFormedTypes<'db>>,
    pub(super) const_dependencies: Vec<TyId<'db>>,

    /// The bounds of the alias parameters that resolving the body's paths
    /// passed through, on their arguments, each with the span of the
    /// expression or pattern whose path it is. They are checked once
    /// inference has found the arguments it supplies.
    path_bounds: Vec<(DynLazySpan<'db>, TraitInstId<'db>)>,
}

/// A closure expression's parameters and captured bindings, in the order of
/// its type's environment fields.
#[derive(Debug, Clone, PartialEq, Eq, Hash, SalsaValue)]
pub struct ClosureInfo<'db> {
    pub params: Vec<LocalBinding<'db>>,
    pub captures: Vec<ClosureCapture<'db>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SalsaValue)]
pub struct ClosureCapture<'db> {
    pub binding: LocalBinding<'db>,
    pub ty: TyId<'db>,
}

struct ActiveClosure<'db> {
    def: ClosureDef<'db>,
    /// The block that contains the closure expression: bindings registered
    /// in it or an outer block are captures.
    boundary_block_idx: usize,
    /// The enclosing body's effect environment, which the closure's body
    /// does not see: what it uses of it are the closure's row's components.
    enclosing_effects: keyed_effect_env::EffectEnv<'db>,
    effects: Vec<ResolvedEffectBindingInfo<'db>>,
    params: Vec<LocalBinding<'db>>,
    captures: IndexMap<LocalBinding<'db>, TyId<'db>>,
}

/// The callable shape a closure literal is expected to implement, from the
/// bound on the parameter it is passed to, deduced before its body is
/// checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ClosureExpectation<'db> {
    /// The shape of each parameter.
    pub(super) params: Vec<Shape<'db>>,
    pub(super) ret: Option<TyId<'db>>,
}

impl<'db> TyCheckEnv<'db> {
    pub(super) fn defer_for(
        &mut self,
        reason: crate::analysis::ty::trait_resolution::PendingReason,
    ) {
        self.pending_dependency
            .get_or_insert_with(|| reason.message().into());
    }

    pub(super) fn new(db: &'db dyn HirAnalysisDb, owner: BodyOwner<'db>) -> Result<Self, ()> {
        let Some(body) = owner.body(db) else {
            return Err(());
        };

        let owner_scope = owner.scope();

        // Compute base assumptions (without effect-derived bounds) up-front
        let (base_preds, base_assumptions) = match owner {
            BodyOwner::Func(func, mode) => {
                // Trait methods implicitly assume `Self: Trait` in their bodies so
                // default method calls resolve against the trait being implemented.
                // A `mut?` bound is the body's mode's.
                let preds = crate::semantic::func_body_assumptions(db, func).at_mode(db, mode);
                let assumptions = preds.extend_all_bounds(db);
                (preds, assumptions)
            }
            BodyOwner::AnonConstBody { .. }
            | BodyOwner::Const(_)
            | BodyOwner::ModGenerate { .. } => {
                let preds = const_body_assumptions(db, owner_scope);
                let assumptions = preds.extend_all_bounds(db);
                (preds, assumptions)
            }
            _ => {
                let empty = PredicateListId::empty_list(db);
                (empty, empty)
            }
        };

        let mut env = Self {
            db,
            owner,
            owner_scope,
            body,
            pat_ty: SecondaryMap::new(),
            expr_ty: SecondaryMap::new(),
            pending_dependency: None,
            rejected_exprs: FxHashSet::default(),
            const_refs: SecondaryMap::new(),
            value_path_refs: SecondaryMap::new(),
            type_construct_lowerings: BTreeMap::new(),
            callables: SecondaryMap::new(),
            diagnostic_callables: BTreeMap::new(),
            semantic_expr_lowering: BTreeMap::new(),
            record_init_lowering: SecondaryMap::new(),
            closure_infos: SecondaryMap::new(),
            resolved_field_index: SecondaryMap::new(),
            scheduler: super::scheduler::WorklistScheduler::new(),
            effect_env: keyed_effect_env::EffectEnv::new(),
            effect_bounds: ThinVec::new(),
            base_assumptions,
            signature: base_assumptions,
            assumptions: base_assumptions,
            var_env: vec![BlockEnv::new(owner_scope, 0, true, VarNodeId(0))],
            var_nodes: vec![VarNode {
                parent: None,
                scope: owner_scope,
                owns_scope: true,
                block_idx: 0,
                binding: None,
            }],
            current_var_node: VarNodeId(0),
            scope_override: None,
            effect_frame_nodes: Vec::new(),
            lexical_sites: Vec::new(),
            binding_block_idx: FxHashMap::default(),
            closure_stack: Vec::new(),
            closure_boundaries: FxHashMap::default(),
            closure_parents: FxHashMap::default(),
            closure_expectations: FxHashMap::default(),
            access_captures: Vec::new(),
            closure_effects: FxHashMap::default(),
            closure_envs: FxHashMap::default(),
            resumed_region: None,
            active_call_params: None,
            row_components: Vec::new(),
            pending_vars: FxHashMap::default(),
            loop_stack: Vec::new(),
            broken_loops: FxHashSet::default(),
            expr_stack: Vec::new(),
            param_bindings: Vec::new(),
            input_bindings: Vec::new(),
            param_products: Vec::new(),
            transport_parts: Vec::new(),
            pat_bindings: SecondaryMap::new(),
            local_borrow_providers: SecondaryMap::new(),
            pat_binding_modes: SecondaryMap::new(),
            pattern_store: PatternStore::default(),
            pattern_status: SecondaryMap::with_default(PatternAnalysisStatus::Invalid),
            call_effect_args: SecondaryMap::new(),
            consumed_accesses: FxHashSet::default(),
            matched_places: FxHashSet::default(),
            inspected_places: FxHashSet::default(),
            place_entries: FxHashSet::default(),
            never_coercions: FxHashSet::default(),
            unsafe_splits: FxHashSet::default(),
            product_args: FxHashSet::default(),
            value_calls: FxHashSet::default(),
            builtin_ops: FxHashMap::default(),
            operator_assigns: FxHashSet::default(),
            rejected_effect_calls: FxHashSet::default(),
            covered_providers: FxHashSet::default(),
            yield_shapes: SecondaryMap::new(),
            for_loop_plans: SecondaryMap::new(),
            path_applications: Vec::new(),
            path_formed_types: FxHashMap::default(),
            path_bounds: Vec::new(),
            const_dependencies: Vec::new(),
        };

        env.enter_scope(body.expr(db));

        match owner {
            BodyOwner::Func(func, mode) => {
                let bindings = func_param_bindings(db, func, mode);
                for (view, &var) in func.params(db).zip(&bindings.params) {
                    if let Some(name) = view.hir(db).and_then(FuncParam::binding_name) {
                        env.register_var_in_current_scope(name, var);
                    };
                }
                env.param_bindings = bindings.params;
                env.input_bindings = bindings.inputs;
                env.param_products = bindings.products;
            }
            BodyOwner::Const(_)
            | BodyOwner::ModGenerate { .. }
            | BodyOwner::AnonConstBody { .. } => {}
            BodyOwner::ContractInit { contract } => {
                let Some(init) = contract.init(db) else {
                    return Ok(env);
                };
                let assumptions = base_assumptions;
                for (idx, param) in init.params(db).data(db).iter().enumerate() {
                    let mut ty = match param
                        .ty
                        .to_opt()
                        .and_then(|ty| ty.without_mode(db).to_opt())
                    {
                        Some(hir_ty) => lower_hir_ty(db, hir_ty, owner_scope, assumptions),
                        None => TyId::invalid(db, InvalidCause::ParseError),
                    };

                    if !ty.is_star_kind(db) {
                        ty = TyId::invalid(db, InvalidCause::Other);
                    }

                    let var = LocalBinding::Param {
                        site: ParamSite::ContractInit(contract),
                        idx,
                        mode: param.mode,
                        ty,
                        is_mut: param.is_mut,
                    };
                    env.param_bindings.push(var);
                    env.input_bindings.push(var);
                    if let Some(name) = param.binding_name() {
                        env.register_var_in_current_scope(name, var);
                    }
                }
            }
            BodyOwner::ContractRecvArm { .. } | BodyOwner::Closure { .. } => {}
        }

        env.register_effect_bindings(base_assumptions);

        // Finalize assumptions by merging in effect-derived bounds
        env.assumptions = if let BodyOwner::Func(func, mode) = owner {
            func_signature(db, func, mode)
        } else {
            let mut preds = base_preds.list(db).to_vec();
            preds.extend(env.effect_bounds.iter().copied());
            PredicateListId::new(db, preds).extend_all_bounds(db)
        };
        env.signature = env.assumptions;

        Ok(env)
    }

    fn register_effect_bindings(&mut self, base_assumptions: PredicateListId<'db>) {
        match self.owner {
            BodyOwner::Func(func, mode) => self.register_func_effect_bindings(func, mode),
            BodyOwner::Const(const_) => self.register_const_effect_bindings(const_),
            BodyOwner::AnonConstBody { body, .. } => {
                if let Some(ItemKind::Const(const_)) = body.scope().parent_item(self.db)
                    && const_.body(self.db).to_opt() == Some(body)
                {
                    self.register_const_effect_bindings(const_);
                }
            }
            BodyOwner::ModGenerate { .. } | BodyOwner::Closure { .. } => {}
            BodyOwner::ContractInit { .. } => {
                self.register_contract_effect_bindings(base_assumptions)
            }
            BodyOwner::ContractRecvArm { .. } => {
                self.register_contract_effect_bindings(base_assumptions)
            }
        }
    }

    fn register_const_effect_bindings(&mut self, const_: Const<'db>) {
        // Bind written witnesses even during error recovery. Only resolve_const_effects
        // decides whether the declaration grants evaluation capabilities.
        let site = EffectParamSite::Const(const_);
        for binding in crate::core::semantic::effect_requirements_for_site(self.db, site) {
            if !matches!(
                binding.key.kind(),
                EffectKeyKind::Type | EffectKeyKind::Trait
            ) {
                continue;
            }
            let idx = binding.binding_idx as usize;
            let Some(resolved_binding) = self.resolved_effect_binding(site, idx) else {
                continue;
            };
            self.register_var_in_current_scope(
                resolved_binding.requirement.binding_name,
                LocalBinding::effect_param(&resolved_binding),
            );
        }
    }

    fn register_func_effect_bindings(&mut self, func: Func<'db>, mode: Option<BorrowKind>) {
        for binding in func.effect_requirements(self.db, mode) {
            if !matches!(
                binding.key.kind(),
                EffectKeyKind::Type | EffectKeyKind::Trait
            ) {
                continue;
            }
            let idx = binding.binding_idx as usize;
            let Some(resolved_binding) =
                self.resolved_effect_binding(EffectParamSite::Func(func, mode), idx)
            else {
                continue;
            };
            self.register_var_in_current_scope(
                resolved_binding.requirement.binding_name,
                LocalBinding::effect_param(&resolved_binding),
            );
        }
        for component in func_row_components(self.db, func, mode) {
            let requirement = component.requirement.clone();
            let provider = row_effect_provider(self.db, self.body.scope(), None, &requirement);
            self.row_components.push(ResolvedEffectBindingInfo {
                requirement,
                provider,
            });
        }
    }

    /// The row component of the function body at `site` numbered `idx`.
    fn row_component(
        &self,
        site: EffectParamSite<'db>,
        idx: usize,
    ) -> Option<&ResolvedEffectBindingInfo<'db>> {
        self.row_components.iter().find(|component| {
            component.requirement.binding_site == site
                && component.requirement.binding_idx as usize == idx
        })
    }

    pub(super) fn row_components(&self) -> &[ResolvedEffectBindingInfo<'db>] {
        &self.row_components
    }

    fn contract_effect_site(&self) -> Option<(Contract<'db>, EffectParamSite<'db>)> {
        match self.owner {
            BodyOwner::ContractInit { contract } => {
                Some((contract, EffectParamSite::ContractInit { contract }))
            }
            BodyOwner::ContractRecvArm {
                contract,
                recv_idx,
                arm_idx,
                ..
            } => Some((
                contract,
                EffectParamSite::ContractRecvArm {
                    contract,
                    recv_idx,
                    arm_idx,
                },
            )),
            BodyOwner::Func(_, _)
            | BodyOwner::Const(_)
            | BodyOwner::ModGenerate { .. }
            | BodyOwner::AnonConstBody { .. }
            | BodyOwner::Closure { .. } => None,
        }
    }

    fn contract_effect_env_view(&self) -> Option<(Contract<'db>, EffectEnvView<'db>)> {
        self.contract_effect_site()
            .map(|(contract, site)| (contract, EffectEnvView::new(site)))
    }

    pub(super) fn semantic_effect_requirement(
        &self,
        site: EffectParamSite<'db>,
        idx: usize,
    ) -> Option<EffectRequirement<'db>> {
        self.resolved_effect_binding(site, idx)
            .map(|binding| binding.requirement)
    }

    pub(super) fn resolved_effect_binding(
        &self,
        site: EffectParamSite<'db>,
        idx: usize,
    ) -> Option<ResolvedEffectBindingInfo<'db>> {
        // A closure's row is the body's own, still being checked.
        if let EffectParamSite::Closure(def) = site {
            return self
                .closure_stack
                .iter()
                .find(|active| active.def == def)
                .map(|active| &active.effects)
                .or_else(|| self.closure_effects.get(&def.expr))?
                .get(idx)
                .cloned();
        }
        if let Some(component) = self.row_component(site, idx) {
            return Some(component.clone());
        }
        EffectEnvView::new(site).resolved_binding(self.db, idx)
    }

    pub(super) fn provider_binding(
        &self,
        site: EffectParamSite<'db>,
        provider_idx: u32,
    ) -> Option<ProviderBinding<'db>> {
        EffectEnvView::new(site)
            .providers(self.db)
            .into_iter()
            .find(|provider| provider.provider_idx == provider_idx)
    }

    pub(super) fn resolved_provider_binding(
        &self,
        site: EffectParamSite<'db>,
        idx: usize,
    ) -> Option<ProviderBinding<'db>> {
        self.resolved_effect_binding(site, idx)
            .map(|binding| binding.provider)
    }

    fn effect_binding_scope(&self, site: EffectParamSite<'db>) -> ScopeId<'db> {
        match site {
            EffectParamSite::Func(func, _) => func.scope(),
            EffectParamSite::Const(const_) => const_.scope(),
            EffectParamSite::ModGenerate(mod_) => {
                mod_.scope().parent(self.db).unwrap_or_else(|| mod_.scope())
            }
            EffectParamSite::Contract(contract)
            | EffectParamSite::ContractInit { contract }
            | EffectParamSite::ContractRecvArm { contract, .. } => contract.scope(),
            EffectParamSite::Closure(def) => def.body.scope(),
        }
    }

    fn resolved_effect_param_ty(
        &self,
        site: EffectParamSite<'db>,
        idx: usize,
    ) -> Option<TyId<'db>> {
        if let EffectParamSite::Closure(_) = site {
            return self
                .resolved_effect_binding(site, idx)?
                .requirement
                .key
                .binding_ty(self.db);
        }
        if let Some(component) = self.row_component(site, idx) {
            return match component.requirement.key {
                EffectRequirementKey::Trait(_) => Some(component.provider.provider_ty),
                _ => component.requirement.key.binding_ty(self.db),
            };
        }
        EffectEnvView::new(site).visible_effect_binding_ty(self.db, idx)
    }

    fn register_contract_effect_bindings(&mut self, _base_assumptions: PredicateListId<'db>) {
        let Some((_contract, view)) = self.contract_effect_env_view() else {
            return;
        };
        for binding in view.requirements(self.db) {
            if !matches!(
                binding.key.kind(),
                EffectKeyKind::Type | EffectKeyKind::Trait
            ) {
                continue;
            }

            if let (Some(provider), Some(trait_inst)) = (
                self.resolved_provider_binding(binding.binding_site, binding.binding_idx as usize),
                binding.key.key_trait(),
            ) {
                self.effect_bounds
                    .push(super::super::instantiate_trait_self(
                        self.db,
                        trait_inst,
                        provider.provider_ty,
                    ));
            }

            let idx = binding.binding_idx as usize;
            let Some(resolved_binding) = self.resolved_effect_binding(binding.binding_site, idx)
            else {
                continue;
            };
            self.register_var_in_current_scope(
                resolved_binding.requirement.binding_name,
                LocalBinding::effect_param(&resolved_binding),
            );
        }
    }

    fn effect_site_quote_frame(&self, site: EffectParamSite<'db>) -> Option<usize> {
        match site {
            EffectParamSite::Func(func, _) => func.scope().data(self.db).quote_frame_id,
            EffectParamSite::Const(const_) => const_.scope().data(self.db).quote_frame_id,
            EffectParamSite::ModGenerate(mod_) => mod_.scope().data(self.db).quote_frame_id,
            EffectParamSite::Contract(contract)
            | EffectParamSite::ContractInit { contract }
            | EffectParamSite::ContractRecvArm { contract, .. } => {
                contract.scope().data(self.db).quote_frame_id
            }
            EffectParamSite::Closure(def) => def
                .body
                .expr_quote_origin(self.db, def.expr)
                .map(|o| o.frame_id)
                .or_else(|| def.body.scope().data(self.db).quote_frame_id),
        }
    }

    fn param_site_quote_frame(&self, site: ParamSite<'db>) -> Option<usize> {
        match site {
            ParamSite::Func(func) => func.scope().data(self.db).quote_frame_id,
            ParamSite::ContractInit(contract) => contract.scope().data(self.db).quote_frame_id,
            ParamSite::Closure(def) | ParamSite::ClosureEnv(def) => def
                .body
                .expr_quote_origin(self.db, def.expr)
                .map(|o| o.frame_id)
                .or_else(|| def.body.scope().data(self.db).quote_frame_id),
            ParamSite::EffectField(effect_site) => self.effect_site_quote_frame(effect_site),
        }
    }

    fn binding_quote_frame(&self, binding: LocalBinding<'db>) -> Option<usize> {
        match binding {
            LocalBinding::Local { pat, .. } => {
                if let Partial::Present(Pat::Path(Partial::Present(pat_path), _)) =
                    pat.data(self.db, self.body)
                {
                    pat_path.local_quote_origin(self.db).map(|o| o.frame_id)
                } else {
                    None
                }
            }
            LocalBinding::Param { site, idx, .. } => {
                if param_name(self.db, site, idx).is_some_and(|n| n.data(self.db) == "self") {
                    None
                } else {
                    self.param_site_quote_frame(site)
                }
            }
            LocalBinding::ParamPart { site, .. } => self.param_site_quote_frame(site),
            LocalBinding::EffectParam { site, .. } => self.effect_site_quote_frame(site),
        }
    }

    fn push_var_node(
        &mut self,
        parent: Option<VarNodeId>,
        scope: ScopeId<'db>,
        owns_scope: bool,
        block_idx: usize,
        binding: Option<(IdentId<'db>, Option<usize>, LocalBinding<'db>)>,
    ) -> VarNodeId {
        let id = VarNodeId(u32::try_from(self.var_nodes.len()).expect("var node arena overflow"));
        self.var_nodes.push(VarNode {
            parent,
            scope,
            owns_scope,
            block_idx,
            binding,
        });
        self.current_var_node = id;
        id
    }

    fn register_var_in_current_scope(&mut self, name: IdentId<'db>, binding: LocalBinding<'db>) {
        let block_idx = self.current_block_idx();
        let frame_id = self.binding_quote_frame(binding);
        let scope = self.scope();
        let owns_scope = self.var_nodes[self.current_var_node.0 as usize].owns_scope;
        self.push_var_node(
            Some(self.current_var_node),
            scope,
            owns_scope,
            block_idx,
            Some((name, frame_id, binding)),
        );
        self.var_env
            .last_mut()
            .expect("scope exists")
            .register_var(name, frame_id, binding);
        self.binding_block_idx.insert(binding, block_idx);
    }

    pub(super) fn typed_expr(&self, expr: ExprId) -> Option<ExprProp<'db>> {
        self.expr_ty[expr].clone()
    }

    pub(super) fn expr_place(&self, expr: ExprId) -> Option<Place<'db>> {
        Place::from_expr_in_body(
            self.db,
            self.body,
            expr,
            |expr| self.typed_expr(expr).and_then(|p| p.binding),
            |expr| self.typed_expr_ty(expr),
            |expr| self.place_entries.contains(&expr),
        )
    }

    /// Returns `true` if `expr` is an assignable, borrowable location: a
    /// binding-rooted place, memory addressed by a pointer, or a place in a
    /// projection's grant.
    pub(super) fn is_place_expr(&self, expr: ExprId) -> bool {
        self.expr_place(expr).is_some()
            || self.is_pointer_place_expr(expr)
            || self.is_grant_place(expr)
    }

    pub(super) fn is_grant_place(&self, expr: ExprId) -> bool {
        is_grant_place_expr(self.db, self.body, expr, &|expr| {
            self.typed_expr(expr)
                .is_some_and(|prop| prop.access().is_some())
        })
    }

    pub(super) fn is_pointer_place_expr(&self, expr: ExprId) -> bool {
        is_pointer_place_expr(self.db, self.body, expr, &mut |expr| {
            self.typed_expr_ty(expr)
        })
    }

    fn typed_expr_ty(&self, expr: ExprId) -> TyId<'db> {
        self.typed_expr(expr).map_or_else(
            || TyId::invalid(self.db, InvalidCause::Other),
            |prop| prop.ty,
        )
    }

    pub(super) fn register_callable(&mut self, expr: ExprId, callable: Callable<'db>) {
        if self.callables[expr].replace(callable).is_some() {
            panic!("callable is already registered for the given expr")
        }
    }

    /// Calls the callee `expr` resolved to at `mode`.
    pub(super) fn set_call_mode(&mut self, expr: ExprId, mode: Option<BorrowKind>) {
        if let Some(callable) = &mut self.callables[expr] {
            callable.set_mode(mode);
        }
        if let Some(callable) = self.diagnostic_callables.get_mut(&expr) {
            callable.set_mode(mode);
        }
        if !self.rejected_exprs.contains(&expr)
            && let Some(SemanticExprLowering::Call { callable }) =
                self.semantic_expr_lowering.get_mut(&expr)
        {
            callable.set_mode(mode);
        }
    }

    pub(super) fn register_const_ref(&mut self, expr: ExprId, const_ref: ConstRef<'db>) {
        if self.const_refs[expr].replace(const_ref).is_some() {
            panic!("const ref is already registered for the given expr")
        }
    }

    pub(super) fn value_path_ref(&self, expr: ExprId) -> Option<ValuePathRef<'db>> {
        self.value_path_refs[expr]
    }

    pub(super) fn register_value_path_ref(&mut self, expr: ExprId, value_path: ValuePathRef<'db>) {
        if self.value_path_refs[expr].replace(value_path).is_some() {
            panic!("value path ref is already registered for the given expr")
        }
    }

    pub(super) fn register_type_construct_lowering(
        &mut self,
        expr: ExprId,
        lowering: super::TypeConstructLowering<'db>,
    ) {
        self.type_construct_lowerings.insert(expr, lowering);
    }

    pub(super) fn register_path_requirements(
        &mut self,
        site_node: BodyPathSite<'db>,
        site: DynLazySpan<'db>,
        requirements: PathRequirements<'db>,
    ) {
        let PathRequirements {
            applications,
            bounds,
            formed_types,
        } = requirements;
        self.path_applications.extend(
            applications
                .into_iter()
                .map(|application| (site.clone(), application)),
        );
        self.path_bounds
            .extend(bounds.into_iter().map(|bound| (site.clone(), bound)));
        self.register_path_formed_types(site_node, formed_types);
    }

    pub(super) fn register_path_formed_types(
        &mut self,
        site_node: BodyPathSite<'db>,
        formed_types: Vec<TyId<'db>>,
    ) {
        if !formed_types.is_empty() {
            let scope = self.scope();
            self.path_formed_types
                .entry(site_node)
                .or_insert_with(|| PathFormedTypes {
                    scope,
                    types: Vec::new(),
                })
                .types
                .extend(formed_types);
        }
    }

    pub(super) fn take_path_formed_types(
        &mut self,
    ) -> FxHashMap<BodyPathSite<'db>, PathFormedTypes<'db>> {
        std::mem::take(&mut self.path_formed_types)
    }

    pub(super) fn take_path_bounds(&mut self) -> Vec<(DynLazySpan<'db>, TraitInstId<'db>)> {
        std::mem::take(&mut self.path_bounds)
    }

    pub(super) fn register_for_loop_plan(&mut self, stmt: StmtId, plan: ForLoopPlan<'db>) {
        if self.for_loop_plans[stmt].replace(plan).is_some() {
            panic!("for loop seq is already registered for the given stmt")
        }
    }

    pub(super) fn callable_expr(&self, expr: ExprId) -> Option<&Callable<'db>> {
        self.callables[expr].as_ref()
    }

    /// The `Option` or `Result` method `expr` calls on a sum shape.
    pub(super) fn sum_shape_op(&self, expr: ExprId) -> Option<SumShapeOp> {
        match self.semantic_expr_lowering.get(&expr) {
            Some(&SemanticExprLowering::SumShape { op, .. }) => Some(op),
            _ => None,
        }
    }

    pub(super) fn expr_const_ref(&self, expr: ExprId) -> Option<ConstRef<'db>> {
        self.const_refs[expr]
    }

    pub(super) fn register_semantic_expr_lowering(
        &mut self,
        expr: ExprId,
        lowering: SemanticExprLowering<'db>,
    ) {
        if self.semantic_expr_lowering.insert(expr, lowering).is_some() {
            panic!("semantic expr lowering is already registered for the given expr")
        }
    }

    pub(super) fn register_record_init_lowering(
        &mut self,
        expr: ExprId,
        lowering: super::RecordInitLowering<'db>,
    ) {
        if self.record_init_lowering[expr].replace(lowering).is_some() {
            panic!("record init lowering is already registered for the given expr")
        }
    }

    pub(super) fn register_resolved_field_index(&mut self, expr: ExprId, field_index: u16) {
        if self.resolved_field_index[expr]
            .replace(field_index)
            .is_some()
        {
            panic!("resolved field index is already registered for the given expr")
        }
    }

    pub(super) fn resolved_field_index(&self, expr: ExprId) -> Option<u16> {
        self.resolved_field_index[expr]
    }

    pub(super) fn register_semantic_call(&mut self, expr: ExprId, callable: Callable<'db>) {
        self.register_callable(expr, callable.clone());
        self.register_semantic_expr_lowering(expr, SemanticExprLowering::Call { callable });
    }

    pub(super) fn register_code_region_intrinsic(
        &mut self,
        expr: ExprId,
        callable: Callable<'db>,
        region_arg: ExprId,
        kind: super::CodeRegionIntrinsicKind,
    ) {
        self.register_callable(expr, callable.clone());
        self.register_semantic_expr_lowering(
            expr,
            SemanticExprLowering::CodeRegionIntrinsic {
                callable,
                region_arg,
                kind,
            },
        );
    }

    pub(super) fn register_const_intrinsic(
        &mut self,
        expr: ExprId,
        callable: Callable<'db>,
        kind: ConstIntrinsicKind,
    ) {
        self.register_callable(expr, callable.clone());
        self.register_semantic_expr_lowering(
            expr,
            SemanticExprLowering::ConstIntrinsic { callable, kind },
        );
    }

    pub(super) fn pattern_store(&self) -> &PatternStore<'db> {
        &self.pattern_store
    }

    /// Returns a callable if the body owner is a function.
    pub(super) fn func(&self) -> Option<CallableDef<'db>> {
        match self.owner {
            BodyOwner::Func(func, _) => func.as_callable(self.db),
            _ => None,
        }
    }

    pub(crate) fn assumptions(&self) -> PredicateListId<'db> {
        // Return the assumptions we computed in new, which includes
        // both generic bounds (if any) AND the effect parameter bounds.
        self.assumptions
    }

    pub(crate) fn base_assumptions(&self) -> PredicateListId<'db> {
        self.base_assumptions
    }

    pub(super) fn body(&self) -> Body<'db> {
        self.body
    }

    pub(super) fn owner(&self) -> BodyOwner<'db> {
        self.owner
    }

    pub(super) fn compute_expected_return(&self) -> TyId<'db> {
        match self.owner {
            BodyOwner::Func(func, _) => {
                let rt = func.return_ty(self.db);
                // A return reported where it is written checks nothing.
                if func.has_explicit_return_ty(self.db)
                    && (!rt.is_star_kind(self.db) || func.return_lacks_mode(self.db))
                {
                    TyId::invalid(self.db, InvalidCause::Other)
                } else {
                    rt
                }
            }
            BodyOwner::Const(const_) => {
                let ty = const_.ty(self.db);
                if ty.is_star_kind(self.db)
                    && !const_.hir_ty(self.db).is_some_and(|hir_ty| {
                        written_type_bounds(self.db, const_.into()).is_ill_formed(hir_ty)
                    })
                {
                    ty
                } else {
                    TyId::invalid(self.db, InvalidCause::Other)
                }
            }
            BodyOwner::ModGenerate { .. } => crate::core::meta::code_ty_for_kind(
                self.db,
                self.owner_scope,
                crate::core::meta::CodeKind::Item,
            )
            .unwrap_or_else(|| TyId::invalid(self.db, InvalidCause::Other)),
            BodyOwner::AnonConstBody { expected, .. } => {
                if expected.is_star_kind(self.db) {
                    expected
                } else {
                    TyId::invalid(self.db, InvalidCause::Other)
                }
            }
            BodyOwner::ContractInit { .. } => TyId::unit(self.db),
            BodyOwner::ContractRecvArm { .. } => {
                let Some(arm) = self.owner.recv_arm(self.db) else {
                    return TyId::invalid(self.db, InvalidCause::Other);
                };
                let Some(ret_ty) = arm.ret_ty else {
                    return TyId::unit(self.db);
                };

                let ty = lower_hir_ty(self.db, ret_ty, self.owner_scope, self.assumptions());
                if ty.is_star_kind(self.db) {
                    ty
                } else {
                    TyId::invalid(self.db, InvalidCause::Other)
                }
            }
            BodyOwner::Closure { ty, .. } => ty.ret_ty(self.db),
        }
    }

    pub(super) fn param_bindings(&self) -> &[LocalBinding<'db>] {
        &self.param_bindings
    }

    /// The shape of `binding` if it is a product parameter's, or an opaque
    /// part of one that a destructured parameter binds whole.
    pub(super) fn param_product(&self, binding: &LocalBinding<'db>) -> Option<&Shape<'db>> {
        param_product(&self.param_products, &self.transport_parts, binding)
    }

    /// Records that the name `pat` binds an opaque part of a destructured
    /// parameter, of `shape`, whole: a transport binding, as an opaque
    /// parameter is.
    pub(super) fn register_transport_part(&mut self, pat: PatId, shape: Shape<'db>) {
        self.transport_parts.push((pat, shape));
    }

    /// Records that parameter `idx` of `site` is a product of `shape`.
    pub(super) fn register_param_product(
        &mut self,
        site: ParamSite<'db>,
        idx: usize,
        shape: Shape<'db>,
    ) {
        self.param_products.push((site, idx, shape));
    }

    pub(super) fn lookup_binding_ty(&self, binding: &LocalBinding<'db>) -> TyId<'db> {
        match binding {
            LocalBinding::Local { pat, .. } => self
                .pat_ty
                .get(*pat)
                .copied()
                .flatten()
                .unwrap_or_else(|| TyId::invalid(self.db, InvalidCause::Other)),

            LocalBinding::Param { ty, .. } | LocalBinding::ParamPart { ty, .. } => *ty,

            LocalBinding::EffectParam { site, idx, .. } => self
                .resolved_effect_param_ty(*site, *idx)
                .unwrap_or_else(|| TyId::invalid(self.db, InvalidCause::Other)),
        }
    }

    pub(super) fn pat_binding(&self, pat: PatId) -> Option<LocalBinding<'db>> {
        self.pat_bindings[pat]
    }

    pub(super) fn consume_access(&mut self, expr: ExprId) {
        self.consumed_accesses.insert(expr);
    }

    pub(super) fn is_consumed_access(&self, expr: ExprId) -> bool {
        self.consumed_accesses.contains(&expr)
    }

    pub(super) fn open_matched_place(
        &mut self,
        expr: ExprId,
        prop: ExprProp<'db>,
        inspected: bool,
    ) {
        self.matched_places.insert(expr);
        if inspected {
            self.inspected_places.insert(expr);
        }
        self.type_expr(expr, prop);
    }

    pub(super) fn is_matched_place(&self, expr: ExprId) -> bool {
        self.matched_places.contains(&expr)
    }

    pub(super) fn record_place_entry(&mut self, expr: ExprId) {
        self.place_entries.insert(expr);
    }

    /// Records whether `expr`, of type `!`, is typed as its context's type;
    /// a new check of `expr` starts without.
    pub(super) fn set_never_coercion(&mut self, expr: ExprId, coerced: bool) {
        if coerced {
            self.never_coercions.insert(expr);
        } else {
            self.never_coercions.remove(&expr);
        }
    }

    pub(super) fn register_builtin_op(&mut self, expr: ExprId, op: BuiltinOp) {
        self.builtin_ops.insert(expr, op);
    }

    pub(super) fn register_operator_assign(&mut self, expr: ExprId) {
        self.operator_assigns.insert(expr);
    }

    pub(super) fn record_unsafe_split(&mut self, tuple: ExprId) {
        self.unsafe_splits.insert(tuple);
    }

    pub(super) fn record_product_arg(&mut self, tuple: ExprId) {
        self.product_args.insert(tuple);
    }

    pub(super) fn is_product_arg(&self, expr: ExprId) -> bool {
        self.product_args.contains(&expr)
    }

    pub(super) fn record_value_call(&mut self, call: ExprId) {
        self.value_calls.insert(call);
    }

    pub(super) fn is_value_call(&self, call: ExprId) -> bool {
        self.value_calls.contains(&call)
    }

    /// Records that the function's own authority covers the resources the
    /// `with` value `expr` names.
    pub(super) fn cover_provider(&mut self, expr: ExprId) {
        self.covered_providers.insert(expr);
    }

    pub(super) fn record_yield_shape(&mut self, expr: ExprId, shape: Shape<'db>) {
        self.yield_shapes[expr] = Some(shape);
    }

    pub(super) fn is_yield_site(&self, expr: ExprId) -> bool {
        self.yield_shapes.get(expr).is_some_and(Option::is_some)
    }

    pub(super) fn is_unsafe_split(&self, expr: ExprId) -> bool {
        self.unsafe_splits.contains(&expr)
    }

    pub(super) fn binding_access(&self, binding: &LocalBinding<'db>) -> Option<BindingAccess> {
        binding_access(binding, |pat| self.pat_binding_modes[pat])
    }

    pub(super) fn binding_has_authority(&self, binding: &LocalBinding<'db>) -> bool {
        binding_has_authority(binding, |pat| self.pat_binding_modes[pat])
    }

    pub(super) fn local_borrow_provider(&self, pat: PatId) -> Option<AddressSpace> {
        self.local_borrow_providers[pat]
    }

    pub(super) fn set_local_borrow_provider(&mut self, pat: PatId, provider: Option<AddressSpace>) {
        self.local_borrow_providers[pat] = provider;
    }

    pub(super) fn set_pat_binding_mode(&mut self, pat: PatId, mode: PatBindingMode) {
        if self.pat_bindings[pat].is_some() {
            self.pat_binding_modes[pat] = Some(mode);
        }
    }

    pub(super) fn discard_pat_binding(&mut self, pat: PatId) {
        let Some(binding) = self.pat_bindings[pat].take() else {
            return;
        };
        self.local_borrow_providers[pat] = None;
        self.pat_binding_modes[pat] = None;
        self.pending_vars.retain(|_, pending| *pending != binding);
    }

    pub(super) fn effect_env_mut(&mut self) -> &mut keyed_effect_env::EffectEnv<'db> {
        &mut self.effect_env
    }

    pub(crate) fn effect_env(&self) -> &keyed_effect_env::EffectEnv<'db> {
        &self.effect_env
    }

    pub(super) fn reject_effect_call(&mut self, call: PendingEffectsTarget) {
        self.rejected_effect_calls.insert(call);
        if let PendingEffectsTarget::Call(expr) = call {
            self.reject_expr_for_lowering(expr);
        }
    }

    pub(super) fn is_effect_call_rejected(&self, call: PendingEffectsTarget) -> bool {
        self.rejected_effect_calls.contains(&call)
    }

    pub(super) fn call_effect_args_mut(
        &mut self,
        call_expr: ExprId,
    ) -> Option<&mut Vec<super::ResolvedEffectArg<'db>>> {
        self.call_effect_args[call_expr].as_mut()
    }

    pub(super) fn push_call_effect_arg(
        &mut self,
        call_expr: ExprId,
        arg: super::ResolvedEffectArg<'db>,
    ) {
        self.call_effect_args[call_expr]
            .get_or_insert_default()
            .push(arg);
    }

    pub(super) fn enter_scope(&mut self, block: ExprId) {
        let (new_scope, owns_scope) = match block.data(self.db, self.body) {
            Partial::Present(Expr::Block(..)) => (ScopeId::Block(self.body, block), true),
            _ => (self.scope(), false),
        };
        let prev = self.current_var_node;
        let block_idx = self.current_block_idx() + 1;
        self.push_var_node(Some(prev), new_scope, owns_scope, block_idx, None);
        let var_env = BlockEnv::new(new_scope, block_idx, owns_scope, prev);
        self.var_env.push(var_env);
    }

    pub(super) fn enter_lexical_scope(&mut self) {
        let scope = self.scope();
        let prev = self.current_var_node;
        let block_idx = self.current_block_idx() + 1;
        self.push_var_node(Some(prev), scope, false, block_idx, None);
        let var_env = BlockEnv::new(scope, block_idx, false, prev);
        self.var_env.push(var_env);
    }

    pub(super) fn leave_scope(&mut self) {
        let popped = self.var_env.pop().unwrap();
        self.current_var_node = popped.prev_var_node;
    }

    /// Starts checking the body of a closure whose expression is in the
    /// current block. Its parameters are registered in a new scope.
    pub(super) fn enter_closure(&mut self, def: ClosureDef<'db>) {
        self.closure_stack.push(ActiveClosure {
            def,
            boundary_block_idx: self.current_block_idx(),
            enclosing_effects: std::mem::replace(
                &mut self.effect_env,
                keyed_effect_env::EffectEnv::new(),
            ),
            effects: Vec::new(),
            params: Vec::new(),
            captures: IndexMap::new(),
        });
        self.enter_lexical_scope();
    }

    pub(super) fn register_closure_param(
        &mut self,
        name: Option<IdentId<'db>>,
        binding: LocalBinding<'db>,
    ) {
        if let Some(active) = self.closure_stack.last_mut() {
            active.params.push(binding);
        }
        match name {
            Some(name) => self.register_var_in_current_scope(name, binding),
            None => {
                self.binding_block_idx
                    .insert(binding, self.current_block_idx());
            }
        }
    }

    /// Ends checking the innermost closure's body, with its parameters and
    /// captures. Moving a capture out of the closure's environment, in its
    /// body or into a closure nested in it, is recorded to be reported if
    /// the value is not `Copy`.
    pub(super) fn leave_closure(
        &mut self,
        expr: ExprId,
    ) -> (ClosureInfo<'db>, Vec<RowComponent<'db>>) {
        let active_def = self
            .closure_stack
            .last()
            .expect("closure stack is non-empty")
            .def;
        let boundary = self
            .closure_stack
            .last()
            .expect("closure stack is non-empty")
            .boundary_block_idx;
        let parent_closure = self
            .closure_stack
            .iter()
            .rev()
            .nth(1)
            .map(|parent| parent.def);
        self.closure_boundaries.insert(active_def, boundary);
        self.closure_parents.insert(active_def, parent_closure);
        // Pre-scan unchecked delayed operands inside this closure so its
        // interned `ClosureTy` capture list includes bindings referenced by
        // arguments that resolve after the closure exits.
        self.prescan_unchecked_arg_captures(active_def);
        self.leave_scope();
        let active = self
            .closure_stack
            .pop()
            .expect("closure stack is non-empty");
        let env = std::mem::replace(&mut self.effect_env, active.enclosing_effects);
        self.closure_envs.insert(expr, env);
        let effects = active
            .effects
            .iter()
            .map(|effect| RowComponent {
                name: effect.requirement.binding_name,
                key: effect.requirement.key.clone(),
                is_mut: effect.requirement.is_mut,
                key_syntax: effect.requirement.binding_ty,
            })
            .collect();
        self.closure_effects.insert(expr, active.effects);
        let info = ClosureInfo {
            params: active.params,
            captures: active
                .captures
                .into_iter()
                .map(|(binding, ty)| ClosureCapture { binding, ty })
                .collect(),
        };
        (info, effects)
    }

    fn prescan_unchecked_arg_captures(&mut self, def: ClosureDef<'db>) {
        let mut unchecked: Vec<(ExprId, VarNodeId)> = Vec::new();
        for task in self.scheduler.iter_tasks() {
            let slots: &[ArgSlot] = match task {
                super::scheduler::ScheduledTask::Method(pending) => &pending.arg_slots,
                super::scheduler::ScheduledTask::LateMethod(pending) => &pending.arg_slots,
                super::scheduler::ScheduledTask::ValueCall(pending) => &pending.arg_slots,
                super::scheduler::ScheduledTask::Index(pending) => {
                    std::slice::from_ref(&pending.rhs_slot)
                }
                _ => continue,
            };
            for slot in slots {
                if let ArgSlot::Unchecked { expr, site, .. } = *slot {
                    let site = self.lexical_site(site);
                    if site.closure_region.closure() == Some(def) {
                        unchecked.push((expr, site.var_node));
                    }
                }
            }
        }
        let mut found = Vec::new();
        for (expr, var_node) in unchecked {
            let mut shadowed = Vec::new();
            self.collect_free_bindings_in_expr(expr, var_node, &mut shadowed, &mut found);
        }
        for binding in found {
            if !matches!(binding, LocalBinding::EffectParam { .. }) {
                let ty = self.lookup_binding_ty(&binding);
                self.record_capture(binding, ty);
            }
        }
    }

    fn collect_free_bindings_in_expr(
        &self,
        expr: ExprId,
        var_node: VarNodeId,
        shadowed: &mut Vec<IdentId<'db>>,
        out: &mut Vec<LocalBinding<'db>>,
    ) {
        use crate::hir_def::Pat;
        let Partial::Present(data) = expr.data(self.db, self.body) else {
            return;
        };
        let collect_pat_names = |pat: PatId, names: &mut Vec<IdentId<'db>>| {
            fn walk<'db>(
                db: &'db dyn HirAnalysisDb,
                body: Body<'db>,
                pat: PatId,
                names: &mut Vec<IdentId<'db>>,
            ) {
                let Partial::Present(data) = pat.data(db, body) else {
                    return;
                };
                match data {
                    Pat::Path(Partial::Present(path), _) if path.is_bare_ident(db) => {
                        if let Some(ident) = path.ident(db).to_opt() {
                            names.push(ident);
                        }
                    }
                    Pat::Tuple(pats) | Pat::PathTuple(_, pats) => {
                        for &p in pats {
                            walk(db, body, p, names);
                        }
                    }
                    Pat::Record(_, fields) => {
                        for field in fields {
                            walk(db, body, field.pat, names);
                        }
                    }
                    Pat::Or(lhs, rhs) => {
                        walk(db, body, *lhs, names);
                        walk(db, body, *rhs, names);
                    }
                    _ => {}
                }
            }
            walk(self.db, self.body, pat, names);
        };
        match data {
            Expr::Path(Partial::Present(path)) if path.is_bare_ident(self.db) => {
                let Some(ident) = path.ident(self.db).to_opt() else {
                    return;
                };
                if shadowed.contains(&ident) {
                    return;
                }
                let ref_frame = path.local_quote_origin(self.db).map(|o| o.frame_id);
                if let Some(binding) = self.lookup_var_at_node(var_node, ident, ref_frame) {
                    out.push(binding);
                }
            }
            Expr::Closure { params, body, .. } => {
                let mark = shadowed.len();
                for param in params.data(self.db) {
                    if let Some(name) = param.binding_name() {
                        shadowed.push(name);
                    }
                }
                self.collect_free_bindings_in_expr(*body, var_node, shadowed, out);
                shadowed.truncate(mark);
            }
            Expr::Block(stmts, _) => {
                let mark = shadowed.len();
                for &stmt in stmts {
                    let Partial::Present(stmt_data) = stmt.data(self.db, self.body) else {
                        continue;
                    };
                    match stmt_data {
                        Stmt::Let(pat, _, init, else_) => {
                            if let Some(init) = init {
                                self.collect_free_bindings_in_expr(*init, var_node, shadowed, out);
                            }
                            if let Some(else_) = else_ {
                                self.collect_free_bindings_in_expr(*else_, var_node, shadowed, out);
                            }
                            collect_pat_names(*pat, shadowed);
                        }
                        Stmt::For(pat, iter, body, _) => {
                            self.collect_free_bindings_in_expr(*iter, var_node, shadowed, out);
                            let inner = shadowed.len();
                            collect_pat_names(*pat, shadowed);
                            self.collect_free_bindings_in_expr(*body, var_node, shadowed, out);
                            shadowed.truncate(inner);
                        }
                        Stmt::While(cond, body) => {
                            let inner = shadowed.len();
                            self.collect_free_bindings_in_cond(*cond, var_node, shadowed, out);
                            self.collect_free_bindings_in_expr(*body, var_node, shadowed, out);
                            shadowed.truncate(inner);
                        }
                        Stmt::Expr(e) | Stmt::Loop(e) | Stmt::Return(Some(e)) | Stmt::Yield(e) => {
                            self.collect_free_bindings_in_expr(*e, var_node, shadowed, out);
                        }
                        Stmt::Break | Stmt::Continue | Stmt::Return(None) => {}
                    }
                }
                shadowed.truncate(mark);
            }
            Expr::If(cond, then, else_) => {
                let inner = shadowed.len();
                self.collect_free_bindings_in_cond(*cond, var_node, shadowed, out);
                self.collect_free_bindings_in_expr(*then, var_node, shadowed, out);
                shadowed.truncate(inner);
                if let Some(else_) = else_ {
                    self.collect_free_bindings_in_expr(*else_, var_node, shadowed, out);
                }
            }
            Expr::Match(scrutinee, Partial::Present(arms)) => {
                self.collect_free_bindings_in_expr(*scrutinee, var_node, shadowed, out);
                for arm in arms {
                    let inner = shadowed.len();
                    collect_pat_names(arm.pat, shadowed);
                    self.collect_free_bindings_in_expr(arm.body, var_node, shadowed, out);
                    shadowed.truncate(inner);
                }
            }
            Expr::With(bindings, body) => {
                for binding in bindings {
                    self.collect_free_bindings_in_expr(binding.value, var_node, shadowed, out);
                }
                self.collect_free_bindings_in_expr(*body, var_node, shadowed, out);
            }
            Expr::Call(callee, args) => {
                self.collect_free_bindings_in_expr(*callee, var_node, shadowed, out);
                for arg in args {
                    self.collect_free_bindings_in_expr(arg.expr, var_node, shadowed, out);
                }
            }
            Expr::MethodCall(recv, _, _, args) => {
                self.collect_free_bindings_in_expr(*recv, var_node, shadowed, out);
                for arg in args {
                    self.collect_free_bindings_in_expr(arg.expr, var_node, shadowed, out);
                }
            }
            Expr::Field(base, _)
            | Expr::Un(base, _)
            | Expr::Cast(base, _)
            | Expr::Try(base)
            | Expr::ArrayRep(base, _) => {
                self.collect_free_bindings_in_expr(*base, var_node, shadowed, out);
            }
            Expr::Bin(lhs, rhs, _) | Expr::Assign(lhs, rhs) | Expr::AugAssign(lhs, rhs, _) => {
                self.collect_free_bindings_in_expr(*lhs, var_node, shadowed, out);
                self.collect_free_bindings_in_expr(*rhs, var_node, shadowed, out);
            }
            Expr::Tuple(elems) | Expr::Array(elems) => {
                for &elem in elems {
                    self.collect_free_bindings_in_expr(elem, var_node, shadowed, out);
                }
            }
            Expr::RecordInit(_, fields) => {
                for field in fields {
                    self.collect_free_bindings_in_expr(field.expr, var_node, shadowed, out);
                }
            }
            Expr::Assert(args) => {
                for arg in args {
                    self.collect_free_bindings_in_expr(arg.expr, var_node, shadowed, out);
                }
            }
            _ => {}
        }
    }

    fn collect_free_bindings_in_cond(
        &self,
        cond: crate::hir_def::CondId,
        var_node: VarNodeId,
        shadowed: &mut Vec<IdentId<'db>>,
        out: &mut Vec<LocalBinding<'db>>,
    ) {
        let Partial::Present(cond_data) = cond.data(self.db, self.body) else {
            return;
        };
        match cond_data {
            crate::hir_def::Cond::Expr(e) => {
                self.collect_free_bindings_in_expr(*e, var_node, shadowed, out);
            }
            crate::hir_def::Cond::Let(pat, e) => {
                self.collect_free_bindings_in_expr(*e, var_node, shadowed, out);
                fn walk<'db>(
                    db: &'db dyn HirAnalysisDb,
                    body: Body<'db>,
                    pat: PatId,
                    names: &mut Vec<IdentId<'db>>,
                ) {
                    let Partial::Present(data) = pat.data(db, body) else {
                        return;
                    };
                    match data {
                        Pat::Path(Partial::Present(path), _) if path.is_bare_ident(db) => {
                            if let Some(ident) = path.ident(db).to_opt() {
                                names.push(ident);
                            }
                        }
                        Pat::Tuple(pats) | Pat::PathTuple(_, pats) => {
                            for &p in pats {
                                walk(db, body, p, names);
                            }
                        }
                        Pat::Record(_, fields) => {
                            for field in fields {
                                walk(db, body, field.pat, names);
                            }
                        }
                        Pat::Or(lhs, rhs) => {
                            walk(db, body, *lhs, names);
                            walk(db, body, *rhs, names);
                        }
                        _ => {}
                    }
                }
                walk(self.db, self.body, *pat, shadowed);
            }
            crate::hir_def::Cond::Bin(lhs, rhs, _) => {
                self.collect_free_bindings_in_cond(*lhs, var_node, shadowed, out);
                self.collect_free_bindings_in_cond(*rhs, var_node, shadowed, out);
            }
        }
    }

    /// The component of the innermost closure's row keyed by `key`, added
    /// as `name` if the row has none, with its provider if it is new. A
    /// component required `mut` anywhere is `mut`. A new trait-keyed
    /// component's provider is assumed to implement the trait for the rest
    /// of the body; a row component has no provider. The row of the late
    /// closure, already checked, is fixed: it gives only a component it has,
    /// `mut` if `is_mut`.
    pub(super) fn closure_effect(
        &mut self,
        key: EffectRequirementKey<'db>,
        name: IdentId<'db>,
        key_syntax: HirTypeId<'db>,
        is_mut: bool,
    ) -> Option<(LocalBinding<'db>, Option<ProvidedEffect<'db>>)> {
        let db = self.db;
        // A trait-keyed component is keyed by its provider: `P: Trait`.
        let same_key = |held: &EffectRequirementKey<'db>| match (held, &key) {
            (EffectRequirementKey::Trait(held), EffectRequirementKey::Trait(key)) => {
                held.def(db) == key.def(db)
                    && held.args(db)[1..] == key.args(db)[1..]
                    && held.assoc_ty_bindings(db) == key.assoc_ty_bindings(db)
            }
            (held, key) => held == key,
        };
        if let Some((CallRegion::Arguments(def), _)) = &self.resumed_region {
            let effect = self.closure_effects[&def.expr]
                .iter()
                .find(|effect| same_key(&effect.requirement.key))?;
            return (!is_mut || effect.requirement.is_mut)
                .then(|| (LocalBinding::effect_param(effect), None));
        }
        let active = self.closure_stack.last_mut()?;
        if let Some(effect) = active
            .effects
            .iter_mut()
            .find(|effect| same_key(&effect.requirement.key))
        {
            effect.requirement.is_mut |= is_mut;
            effect.provider.is_mut |= is_mut;
            return Some((LocalBinding::effect_param(effect), None));
        }
        let requirement = EffectRequirement {
            binding_name: name,
            key,
            is_mut,
            binding_site: EffectParamSite::Closure(active.def),
            binding_idx: active.effects.len() as u32,
            binding_ty: key_syntax,
        };
        let mut info = ResolvedEffectBindingInfo {
            provider: row_effect_provider(
                db,
                active.def.body.scope(),
                Some(active.def.expr),
                &requirement,
            ),
            requirement,
        };
        let provider_ty = info.provider.provider_ty;
        // The body assumes its provider meets the key. The key keeps the
        // trait's own `Self` for its provider, for the row's to fill.
        let bound = info
            .requirement
            .key
            .key_trait()
            .map(|key| super::super::instantiate_trait_self(db, key, provider_ty));
        if let EffectRequirementKey::Trait(inst) = info.requirement.key {
            info.requirement.key = EffectRequirementKey::Trait(inst.with_self_ty(db, provider_ty));
        }
        let binding = LocalBinding::effect_param(&info);
        // A row is forwarded whole, never provided.
        let provided = match info.requirement.key {
            EffectRequirementKey::Trait(_) => Some(provider_ty),
            ref key => key.binding_ty(db),
        }
        .map(|ty| ProvidedEffect {
            origin: EffectOrigin::Param(binding),
            ty,
            is_mut: true,
        });
        active.effects.push(info);
        if let Some(bound) = bound {
            let mut preds = self.assumptions.list(db).to_vec();
            preds.push(bound);
            self.assumptions = PredicateListId::new(db, preds).extend_all_bounds(db);
        }
        Some((binding, provided))
    }

    /// Marks effect `idx` of `closure`'s row as used `mut`, returning whether
    /// it is: the row of a closure already checked is fixed.
    pub(super) fn require_mut_closure_effect(
        &mut self,
        closure: ClosureDef<'db>,
        idx: usize,
    ) -> bool {
        match self
            .closure_stack
            .iter_mut()
            .find(|active| active.def == closure)
        {
            Some(active) => {
                if let Some(effect) = active.effects.get_mut(idx) {
                    effect.requirement.is_mut = true;
                    effect.provider.is_mut = true;
                }
                true
            }
            None => self
                .closure_effects
                .get(&closure.expr)
                .and_then(|effects| effects.get(idx))
                .is_some_and(|effect| effect.requirement.is_mut),
        }
    }

    /// Captures the full immutable lexical authority at the current AST site
    /// into the persistent arena (O(1) 4-byte `SiteId`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn capture_lexical_site(
        &mut self,
        enclosing_expr: Option<ExprId>,
        expected_return: TyId<'db>,
        projection_shape: Option<Shape<'db>>,
        explicit_yields: bool,
        loop_target: Option<StmtId>,
        overflow: crate::analysis::semantic::Overflow,
    ) -> SiteId {
        let closure_region = match &self.resumed_region {
            Some((region, _)) => *region,
            None => match self.closure_stack.last() {
                Some(active) => CallRegion::Lexical(active.def),
                None => CallRegion::Body,
            },
        };
        let quote_origin =
            enclosing_expr.and_then(|expr| self.body.expr_quote_origin(self.db, expr));
        let effect_frame = self
            .effect_env
            .capture_with_frames(&mut self.effect_frame_nodes);
        let id =
            SiteId(u32::try_from(self.lexical_sites.len()).expect("lexical site arena overflow"));
        self.lexical_sites.push(LexicalSite {
            parent: None,
            scope: self.scope(),
            quote_origin,
            var_node: self.current_var_node,
            effect_frame,
            closure_region,
            enclosing_expr,
            expected_return,
            projection_shape,
            explicit_yields,
            loop_target,
            overflow,
            in_unsafe: false,
        });
        id
    }

    pub(super) fn lexical_site(&self, site: SiteId) -> &LexicalSite<'db> {
        &self.lexical_sites[site.0 as usize]
    }

    #[cfg(test)]
    pub(super) fn set_lexical_site_scope_for_test(&mut self, site: SiteId, scope: ScopeId<'db>) {
        self.lexical_sites[site.0 as usize].scope = scope;
    }

    pub(super) fn site_closure(&self, site: SiteId) -> Option<ClosureDef<'db>> {
        self.lexical_site(site).closure_region.closure()
    }

    pub(super) fn replace_scope(
        &mut self,
        scope: ScopeId<'db>,
    ) -> Option<(VarNodeId, ScopeId<'db>)> {
        self.scope_override.replace((self.current_var_node, scope))
    }

    /// Resumes the immutable lexical authority captured in `site`: restores
    /// variable lookup node, `site.scope`, `with` frame chain, closure region
    /// (`Arguments` when the closure has already closed so its sealed row
    /// cannot widen), nested `resumed_region`, and pushes `site.enclosing_expr`
    /// onto `expr_stack`.
    pub(super) fn enter_lexical_site_env(&mut self, site_id: SiteId) -> SavedLexicalEnv<'db> {
        let site = self.lexical_sites[site_id.0 as usize].clone();
        let prev_var_node = std::mem::replace(&mut self.current_var_node, site.var_node);
        let prev_scope_override = self.replace_scope(site.scope);
        let prev_expr_stack_len = self.expr_stack.len();
        let prev_resumed = self.resumed_region.take();
        let prev_loop_stack = std::mem::take(&mut self.loop_stack);
        if let Some(loop_target) = site.loop_target {
            self.loop_stack.push(loop_target);
        }
        let mut swapped_closure_env = None;
        let mut saved_prev_resumed = None;
        let mut saved_with_frames = None;
        if let Some(def) = site.closure_region.closure()
            && self
                .closure_stack
                .last()
                .is_none_or(|active| active.def != def)
            && !matches!(&prev_resumed, Some((CallRegion::Arguments(active), _)) if *active == def)
        {
            let env = self
                .closure_envs
                .remove(&def.expr)
                .expect("a checked closure keeps its effect environment");
            let enclosing = std::mem::replace(&mut self.effect_env, env);
            self.resumed_region = Some((CallRegion::Arguments(def), enclosing));
            saved_prev_resumed = prev_resumed;
            swapped_closure_env = Some(def);
        } else if let Some((region, enclosing)) = prev_resumed {
            self.resumed_region = Some((region, enclosing));
        }
        let reopened_frames = if self.effect_env.frame_count() == 1 {
            self.effect_env
                .reopen_frame_chain(&self.effect_frame_nodes, site.effect_frame);
            true
        } else if swapped_closure_env.is_none() {
            // Re-entering a different site while an outer `with` frame is open:
            // save and restore the current `with` chain cleanly.
            let saved = self
                .effect_env
                .capture_with_frames(&mut self.effect_frame_nodes);
            saved_with_frames = Some(saved);
            self.effect_env.close_with_frames();
            self.effect_env
                .reopen_frame_chain(&self.effect_frame_nodes, site.effect_frame);
            true
        } else {
            false
        };
        if let Some(enclosing_expr) = site.enclosing_expr {
            self.expr_stack.push(enclosing_expr);
        }
        SavedLexicalEnv {
            prev_var_node,
            prev_scope_override,
            prev_expr_stack_len,
            swapped_closure_env,
            prev_resumed: saved_prev_resumed,
            prev_loop_stack,
            reopened_frames,
            saved_with_frames,
        }
    }

    pub(super) fn leave_lexical_site_env(&mut self, saved: SavedLexicalEnv<'db>) {
        self.expr_stack.truncate(saved.prev_expr_stack_len);
        self.loop_stack = saved.prev_loop_stack;
        if saved.reopened_frames {
            self.effect_env.close_with_frames();
            if let Some(prev_frames) = saved.saved_with_frames {
                self.effect_env
                    .reopen_frame_chain(&self.effect_frame_nodes, prev_frames);
            }
        }
        if saved.swapped_closure_env.is_some()
            && let Some((CallRegion::Arguments(def), enclosing)) = self.resumed_region.take()
        {
            let env = std::mem::replace(&mut self.effect_env, enclosing);
            self.closure_envs.insert(def.expr, env);
            self.resumed_region = saved.prev_resumed;
        }
        self.scope_override = saved.prev_scope_override;
        self.current_var_node = saved.prev_var_node;
    }

    /// The checked closure a deferred call being resolved is in.
    pub(super) fn late_closure(&self) -> Option<ClosureDef<'db>> {
        match &self.resumed_region {
            Some((CallRegion::Arguments(def), _)) => Some(*def),
            _ => None,
        }
    }

    pub(super) fn in_closure(&self) -> bool {
        !self.closure_stack.is_empty()
    }

    pub(super) fn set_active_call_params(
        &mut self,
        active: Option<(ExprId, Vec<super::callable::CallParam<'db>>)>,
    ) -> Option<(ExprId, Vec<super::callable::CallParam<'db>>)> {
        std::mem::replace(&mut self.active_call_params, active)
    }

    #[allow(dead_code)]
    pub(super) fn active_call_params(
        &self,
    ) -> Option<(ExprId, &[super::callable::CallParam<'db>])> {
        self.active_call_params
            .as_ref()
            .map(|(expr, params)| (*expr, params.as_slice()))
    }

    /// Whether the body is a `Drop::drop`, which declares no effects.
    pub(super) fn in_drop(&self) -> bool {
        matches!(self.owner, BodyOwner::Func(func, _) if implements_drop(self.db, func))
    }

    pub(super) fn record_access_capture(
        &mut self,
        expr: ExprId,
        binding: LocalBinding<'db>,
        ty: TyId<'db>,
    ) {
        self.access_captures.push((expr, binding, ty));
    }

    pub(super) fn take_access_captures(&mut self) -> Vec<(ExprId, LocalBinding<'db>, TyId<'db>)> {
        std::mem::take(&mut self.access_captures)
    }

    fn innermost_closure_boundary(&self) -> Option<usize> {
        match &self.resumed_region {
            Some((CallRegion::Arguments(def), _)) => self.closure_boundaries.get(def).copied(),
            _ => self
                .closure_stack
                .last()
                .map(|active| active.boundary_block_idx),
        }
    }

    /// Whether `binding`, used in the innermost closure being checked (or in a
    /// delayed argument of a closed closure under `CallRegion::Arguments`), is
    /// one of its captures.
    pub(super) fn binding_is_capture(&self, binding: LocalBinding<'db>) -> bool {
        self.innermost_closure_boundary().is_some_and(|boundary| {
            self.binding_block_idx
                .get(&binding)
                .is_some_and(|&idx| idx <= boundary)
        })
    }

    /// Records `binding`, of type `ty`, as a capture of every closure being
    /// checked (or resumed via `CallRegion::Arguments`) that it is outside of.
    pub(super) fn record_capture(&mut self, binding: LocalBinding<'db>, ty: TyId<'db>) {
        let Some(&binding_block_idx) = self.binding_block_idx.get(&binding) else {
            return;
        };
        if let Some((CallRegion::Arguments(mut def), _)) = self
            .resumed_region
            .as_ref()
            .map(|(region, _)| (*region, ()))
        {
            loop {
                if let Some(&boundary) = self.closure_boundaries.get(&def)
                    && binding_block_idx <= boundary
                    && let Some(info) = self.closure_infos[def.expr].as_mut()
                    && !info.captures.iter().any(|c| c.binding == binding)
                {
                    info.captures.push(ClosureCapture { binding, ty });
                }
                match self.closure_parents.get(&def).copied().flatten() {
                    Some(parent) => def = parent,
                    None => break,
                }
            }
        }
        for active in &mut self.closure_stack {
            if binding_block_idx <= active.boundary_block_idx {
                active.captures.entry(binding).or_insert(ty);
            }
        }
    }

    pub(super) fn swap_loop_stack(&mut self, loop_stack: Vec<StmtId>) -> Vec<StmtId> {
        std::mem::replace(&mut self.loop_stack, loop_stack)
    }

    pub(super) fn expect_closure(&mut self, expr: ExprId, expectation: ClosureExpectation<'db>) {
        self.closure_expectations.insert(expr, expectation);
    }

    pub(super) fn take_closure_expectation(
        &mut self,
        expr: ExprId,
    ) -> Option<ClosureExpectation<'db>> {
        self.closure_expectations.remove(&expr)
    }

    pub(super) fn register_closure_info(&mut self, expr: ExprId, info: ClosureInfo<'db>) {
        self.closure_infos[expr] = Some(info);
    }

    pub(super) fn enter_loop(&mut self, stmt: StmtId) {
        self.loop_stack.push(stmt);
    }

    pub(super) fn leave_loop(&mut self) {
        self.loop_stack.pop();
    }

    pub(super) fn current_loop(&self) -> Option<StmtId> {
        self.loop_stack.last().copied()
    }

    pub(super) fn break_loop(&mut self, stmt: StmtId) {
        self.broken_loops.insert(stmt);
    }

    pub(super) fn is_broken_loop(&self, stmt: StmtId) -> bool {
        self.broken_loops.contains(&stmt)
    }

    pub(super) fn enter_expr(&mut self, expr: ExprId) {
        self.expr_stack.push(expr);
    }

    pub(super) fn leave_expr(&mut self) {
        self.expr_stack.pop();
    }

    pub(super) fn parent_expr(&self) -> Option<ExprId> {
        self.expr_stack.iter().nth_back(1).copied()
    }

    pub(super) fn reject_expr_for_lowering(&mut self, expr: ExprId) {
        self.rejected_exprs.insert(expr);
        if let Some(lowering) = self.semantic_expr_lowering.remove(&expr) {
            let callable = match lowering {
                SemanticExprLowering::Call { callable }
                | SemanticExprLowering::CodeRegionIntrinsic { callable, .. }
                | SemanticExprLowering::ConstIntrinsic { callable, .. }
                | SemanticExprLowering::SumShape {
                    method: callable, ..
                } => callable,
            };
            self.diagnostic_callables.entry(expr).or_insert(callable);
        }
    }

    pub(super) fn reject_call_for_lowering(&mut self, expr: ExprId, callable: Callable<'db>) {
        self.rejected_exprs.insert(expr);
        self.semantic_expr_lowering.remove(&expr);
        self.callables[expr] = Some(callable.clone());
        self.diagnostic_callables.insert(expr, callable);
    }

    pub(super) fn is_rejected_for_lowering(&self, expr: ExprId) -> bool {
        self.rejected_exprs.contains(&expr)
    }

    pub(super) fn type_expr(&mut self, expr: ExprId, typed: ExprProp<'db>) {
        self.expr_ty[expr] = Some(typed);
    }

    pub(super) fn type_pat(&mut self, pat: PatId, ty: TyId<'db>) {
        self.pat_ty[pat] = Some(ty);
    }

    pub(super) fn pat_ty(&self, pat: PatId) -> Option<TyId<'db>> {
        self.pat_ty.get(pat).copied().flatten()
    }

    pub(super) fn alloc_validated_pat(&mut self, pat: ValidatedPat<'db>) -> ValidatedPatId {
        self.pattern_store.alloc(pat)
    }

    pub(super) fn set_pattern_status(&mut self, pat: PatId, status: PatternAnalysisStatus) {
        match status {
            PatternAnalysisStatus::Ready(root) => self.pattern_store.set_root(pat, root),
            PatternAnalysisStatus::Invalid => self.pattern_store.clear_root(pat),
        }
        self.pattern_status[pat] = status;
    }

    /// Registers a new pending binding.
    ///
    /// This function adds a binding to the list of pending variables. If a
    /// binding with the same name already exists, it returns the existing
    /// binding. Otherwise, it returns `None`.
    ///
    /// To flush pending bindings to the designated scope, call
    /// [`flush_pending_bindings`] in the scope.
    ///
    /// # Arguments
    ///
    /// * `name` - The identifier of the variable.
    /// * `binding` - The local binding to be registered.
    ///
    /// # Returns
    ///
    /// * `Some(LocalBinding)` if a binding with the same name already exists.
    /// * `None` if the binding was successfully registered.
    pub(super) fn register_pending_binding(
        &mut self,
        name: IdentId<'db>,
        binding: LocalBinding<'db>,
    ) -> Option<LocalBinding<'db>> {
        // Also store in pat_bindings for transfer to TypedBody
        if let LocalBinding::Local { pat, .. } = binding {
            self.pat_bindings[pat] = Some(binding);
            if self.pat_binding_modes[pat].is_none() {
                self.pat_binding_modes[pat] = Some(PatBindingMode::ByValue);
            }
        }
        self.pending_vars.insert(name, binding)
    }

    /// The binding `name` names at this point of the body, if a binding has
    /// it.
    pub(super) fn visible_binding(&self, name: IdentId<'db>) -> Option<LocalBinding<'db>> {
        self.lookup_var_at_node(self.current_var_node, name, None)
    }

    pub(super) fn lookup_var_at_node(
        &self,
        mut node_id: VarNodeId,
        var: IdentId<'db>,
        ref_frame: Option<usize>,
    ) -> Option<LocalBinding<'db>> {
        loop {
            let node = &self.var_nodes[node_id.0 as usize];
            if let Some((name, bind_frame, binding)) = node.binding
                && name == var
            {
                let compatible = match (ref_frame, bind_frame) {
                    (Some(r), Some(b)) => r == b,
                    _ => true,
                };
                if compatible {
                    return Some(binding);
                }
            }
            match node.parent {
                Some(parent) => node_id = parent,
                None => return None,
            }
        }
    }

    pub(super) fn current_var_node(&self) -> VarNodeId {
        self.current_var_node
    }

    pub(super) fn var_node(&self, id: VarNodeId) -> &VarNode<'db> {
        &self.var_nodes[id.0 as usize]
    }

    /// Flushes all pending variable bindings into the current variable
    /// environment.
    ///
    /// This function moves all pending bindings from the `pending_vars` map
    /// into the latest `BlockEnv` in `var_env`. After this operation, the
    /// `pending_vars` map will be empty.
    pub(super) fn flush_pending_bindings(&mut self) {
        let block_idx = self.current_block_idx();
        let pending: Vec<_> = self.pending_vars.drain().collect();
        for (name, binding) in pending {
            let frame_id = self.binding_quote_frame(binding);
            let scope = self.scope();
            let owns_scope = self.var_nodes[self.current_var_node.0 as usize].owns_scope;
            self.push_var_node(
                Some(self.current_var_node),
                scope,
                owns_scope,
                block_idx,
                Some((name, frame_id, binding)),
            );
            self.var_env
                .last_mut()
                .unwrap()
                .register_var(name, frame_id, binding);
            self.binding_block_idx.insert(binding, block_idx);
        }
    }

    pub(super) fn clear_pending_bindings(&mut self) {
        self.pending_vars.clear();
    }

    pub(super) fn register_trait_obligation(
        &mut self,
        obligation: TraitObligation<'db>,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::Obligation(obligation))
    }

    pub(super) fn deferred_len(&self) -> usize {
        self.scheduler.checkpoint_len()
    }

    pub(super) fn truncate_deferred_tasks(&mut self, len: usize) {
        self.scheduler.rollback_to_len(len);
    }

    pub(super) fn register_pending_method(
        &mut self,
        pending: PendingMethod<'db>,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::Method(pending))
    }

    /// The goals of the trait obligations that still wait.
    pub(super) fn pending_obligation_goals(&self) -> Vec<TraitInstId<'db>> {
        self.scheduler.pending_obligation_goals()
    }

    /// The retained type equalities that still wait.
    pub(super) fn pending_type_equalities(&self) -> Vec<TypeEquality<'db>> {
        self.scheduler.pending_type_equalities()
    }

    pub(super) fn register_pending_effects(
        &mut self,
        pending: PendingEffects,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::Effects(pending))
    }

    pub(super) fn take_pending_effects(&mut self) -> Vec<PendingEffects> {
        self.scheduler.take_all_effects()
    }

    pub(super) fn wake_expr(&mut self, expr: ExprId) {
        self.scheduler.wake_expr(expr);
    }

    pub(super) fn wake_closure(&mut self, closure_expr: ExprId) {
        self.scheduler.wake_closure(closure_expr);
    }

    pub(super) fn has_pending_expr(&self, expr: ExprId) -> bool {
        self.scheduler.has_pending_expr(expr)
    }

    pub(super) fn expr_producer(&self, expr: ExprId) -> Option<super::scheduler::TaskId> {
        self.scheduler.expr_producer(expr)
    }

    pub(super) fn register_pending_index(
        &mut self,
        pending: PendingIndex<'db>,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::Index(pending))
    }

    pub(super) fn register_pending_field(
        &mut self,
        pending: PendingField<'db>,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::Field(pending))
    }

    pub(super) fn register_pending_late_method(
        &mut self,
        pending: PendingLateMethod<'db>,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::LateMethod(pending))
    }

    pub(super) fn register_pending_value_call(
        &mut self,
        pending: PendingValueCall<'db>,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::ValueCall(pending))
    }

    pub(super) fn register_pending_try(
        &mut self,
        pending: PendingTry<'db>,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::Try(pending))
    }

    pub(super) fn register_pending_binary(
        &mut self,
        pending: PendingBinary<'db>,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::Binary(pending))
    }

    pub(super) fn register_pending_unary(
        &mut self,
        pending: PendingUnary<'db>,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::Unary(pending))
    }

    pub(super) fn register_pending_cast(
        &mut self,
        pending: PendingCast<'db>,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::Cast(pending))
    }

    pub(super) fn register_pending_mut_demand(
        &mut self,
        pending: PendingMutDemand<'db>,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::MutDemand(pending))
    }

    pub(super) fn pop_ready_in(
        &mut self,
        closure: Option<ClosureDef<'db>>,
    ) -> Option<(
        super::scheduler::TaskId,
        super::scheduler::ScheduledTask<'db>,
    )> {
        let sites = &self.lexical_sites;
        self.scheduler.pop_ready(|task| match closure {
            None => true,
            Some(def) => match task.site() {
                Some(site) => sites[site.0 as usize].closure_region.closure() == Some(def),
                None => true,
            },
        })
    }

    /// The effect providers of the call `expr`, resolved after it was
    /// registered.
    pub(super) fn set_call_effect_providers(
        &mut self,
        expr: ExprId,
        providers: &[EffectProviderSpecialization<'db>],
    ) {
        if let Some(callable) = &mut self.callables[expr] {
            *callable.effect_providers_mut() = providers.to_vec();
        }
        if let Some(callable) = self.diagnostic_callables.get_mut(&expr) {
            *callable.effect_providers_mut() = providers.to_vec();
        }
        if !self.rejected_exprs.contains(&expr)
            && let Some(lowering) = self.semantic_expr_lowering.get_mut(&expr)
        {
            *lowering.callable_mut().effect_providers_mut() = providers.to_vec();
        }
    }

    pub(super) fn for_loop_plan(&self, stmt: StmtId) -> Option<&ForLoopPlan<'db>> {
        self.for_loop_plans[stmt].as_ref()
    }

    pub(super) fn set_for_loop_call(
        &mut self,
        stmt: StmtId,
        step: usize,
        call: super::stmt::ForLoopCall<'db>,
    ) {
        if let Some(plan) = &mut self.for_loop_plans[stmt] {
            plan.calls[step] = call;
        }
    }

    /// Whether a method call or deferred consumer in `closure`'s body waits to resolve.
    pub(super) fn has_pending_work_in(&self, closure: ClosureDef<'db>) -> bool {
        self.scheduler
            .has_pending_work_in(closure, |site| self.site_closure(site))
    }

    pub(super) fn register_pending_negation(
        &mut self,
        pending: PendingNegation,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::Negation(pending))
    }

    #[allow(dead_code)]
    pub(super) fn take_pending_negation(&mut self, expr: ExprId) {
        self.scheduler.take_negation(expr);
    }

    pub(super) fn register_type_equality(
        &mut self,
        equality: TypeEquality<'db>,
    ) -> super::scheduler::TaskId {
        self.scheduler
            .push(super::scheduler::ScheduledTask::TypeEquality(equality))
    }

    /// Completes the type checking environment by finalizing pending trait
    /// obligations and folding types with the unification table.
    ///
    /// # Arguments
    ///
    /// * `table` - A mutable reference to the unification table used for type
    ///   unification.
    ///
    /// # Returns
    ///
    /// * A tuple containing the `TypedBody` and a vector of `FuncBodyDiag`.
    ///
    /// The `TypedBody` includes the body of the function, pattern types,
    /// expression types, and callables, all of which have been folded with
    /// the unification table.
    ///
    pub(super) fn finish(mut self, table: &mut UnificationTable<'db>) -> TypedBody<'db> {
        let mut prober = Prober::new(table, self.scope());

        self.expr_ty
            .values_mut()
            .flatten()
            .for_each(|ty| *ty = ty.clone().fold_with(self.db, &mut prober));

        self.pat_ty
            .values_mut()
            .flatten()
            .for_each(|ty| *ty = ty.fold_with(self.db, &mut prober));
        self.yield_shapes
            .values_mut()
            .flatten()
            .for_each(|shape| *shape = shape.clone().fold_with(self.db, &mut prober));

        self.const_refs
            .values_mut()
            .flatten()
            .for_each(|cref| *cref = (*cref).fold_with(self.db, &mut prober));

        self.call_effect_args
            .values_mut()
            .flatten()
            .for_each(|args| {
                for arg in args {
                    arg.instantiated_key_ty = arg
                        .instantiated_key_ty
                        .map(|ty| ty.fold_with(self.db, &mut prober));
                    arg.provider_target_ty = arg
                        .provider_target_ty
                        .map(|ty| ty.fold_with(self.db, &mut prober));
                }
            });
        let assumptions = self.assumptions.fold_with(self.db, &mut prober);
        let signature = self.signature.fold_with(self.db, &mut prober);
        let pattern_store = self.pattern_store.fold_with(self.db, &mut prober);

        self.diagnostic_callables
            .values_mut()
            .for_each(|callable| *callable = callable.clone().fold_with(self.db, &mut prober));
        self.semantic_expr_lowering
            .values_mut()
            .for_each(|lowering| *lowering = lowering.clone().fold_with(self.db, &mut prober));
        self.record_init_lowering
            .values_mut()
            .flatten()
            .for_each(|lowering| *lowering = (*lowering).fold_with(self.db, &mut prober));

        self.for_loop_plans
            .values_mut()
            .flatten()
            .for_each(|plan| *plan = plan.clone().fold_with(self.db, &mut prober));
        // Each trait goal a call or constant uses is now final: prove it once,
        // here, for every later stage.
        let solve_cx = TraitSolveCx::new(self.db, prober.scope).with_assumptions(assumptions);
        for callable in self
            .semantic_expr_lowering
            .values_mut()
            .flat_map(SemanticExprLowering::callables_mut)
        {
            callable.record_evidence(self.db, solve_cx, &mut prober.pending);
            callable.record_bound_evidence(self.db, solve_cx);
        }
        for plan in self.for_loop_plans.values_mut().flatten() {
            for call in &mut plan.calls {
                call.callable
                    .record_evidence(self.db, solve_cx, &mut prober.pending);
                call.callable.record_bound_evidence(self.db, solve_cx);
            }
        }
        for const_ref in self.const_refs.values_mut().flatten() {
            if let ConstRef::TraitConst { use_, evidence, .. } = const_ref {
                *evidence = prove_reporting(
                    self.db,
                    use_.solve_cx(self.db),
                    use_.inst(),
                    &mut prober.pending,
                );
            }
            const_ref.record_bound_evidence(self.db);
        }
        self.closure_infos
            .values_mut()
            .flatten()
            .for_each(|info| *info = info.clone().fold_with(self.db, &mut prober));
        self.path_applications
            .iter_mut()
            .for_each(|(_, ty)| *ty = ty.fold_with(self.db, &mut prober));
        let mut expr_place = SecondaryMap::new();
        let mut expr_places: PrimaryMap<super::ExprPlaceId, Place<'db>> = PrimaryMap::new();
        for expr in self.body.exprs(self.db).keys() {
            if let Some(place) = Place::from_expr_in_body(
                self.db,
                self.body,
                expr,
                |expr| self.expr_ty[expr].as_ref().and_then(|prop| prop.binding),
                |expr| {
                    self.expr_ty[expr].as_ref().map_or_else(
                        || TyId::invalid(self.db, InvalidCause::Other),
                        |prop| prop.ty,
                    )
                },
                |expr| self.place_entries.contains(&expr),
            ) {
                let place_id = expr_places.push(place);
                expr_place[expr] = place_id.into();
            }
        }
        let result_ty = self.expr_ty[self.body.expr(self.db)].as_ref().map_or_else(
            || TyId::invalid(self.db, InvalidCause::Other),
            |prop| prop.ty,
        );

        TypedBodyTables {
            pending_dependency: self
                .pending_dependency
                .or_else(|| prober.pending.map(|reason| reason.message().to_owned())),
            written_target_types: Vec::new(),
            body: Some(self.body),
            result_ty,
            signature,
            assumptions,
            pat_ty: self.pat_ty,
            expr_ty: self.expr_ty,
            rejected_exprs: self.rejected_exprs,
            yield_shapes: self.yield_shapes,
            place_entries: self.place_entries,
            never_coercions: self.never_coercions,
            unsafe_splits: self.unsafe_splits,
            product_args: self.product_args,
            value_calls: self.value_calls,
            builtin_ops: self.builtin_ops,
            operator_assigns: self.operator_assigns,
            matched_places: self.matched_places,
            inspected_places: self.inspected_places,
            rejected_effect_calls: self.rejected_effect_calls,
            covered_providers: self.covered_providers,
            const_refs: self.const_refs,
            value_path_refs: self.value_path_refs,
            type_construct_lowerings: self.type_construct_lowerings,
            diagnostic_callables: self.diagnostic_callables,
            semantic_expr_lowering: self.semantic_expr_lowering,
            record_init_lowering: self.record_init_lowering,
            closure_infos: self.closure_infos,
            resolved_field_index: self.resolved_field_index,
            call_effect_args: self.call_effect_args,
            return_borrow_provider: None,
            param_bindings: self.param_bindings,
            input_bindings: self.input_bindings,
            param_products: self.param_products,
            transport_parts: self.transport_parts,
            pat_bindings: self.pat_bindings,
            pat_binding_modes: self.pat_binding_modes,
            pattern_store,
            pattern_status: self.pattern_status,
            for_loop_plans: self.for_loop_plans,
            expr_place,
            expr_places,
            path_applications: self.path_applications,
            const_dependencies: self.const_dependencies,
        }
        .into()
    }

    pub(super) fn expr_data(&self, expr: ExprId) -> &'db Partial<Expr<'db>> {
        expr.data(self.db, self.body)
    }

    pub(super) fn stmt_data(&self, stmt: StmtId) -> &'db Partial<Stmt<'db>> {
        stmt.data(self.db, self.body)
    }

    pub(crate) fn scope(&self) -> ScopeId<'db> {
        if let Some((node, scope)) = self.scope_override
            && node == self.current_var_node
        {
            return scope;
        }
        self.var_nodes[self.current_var_node.0 as usize].scope
    }

    pub(super) fn current_block_idx(&self) -> usize {
        self.var_nodes[self.current_var_node.0 as usize].block_idx
    }

    pub(super) fn lookup_var_in_current_block(
        &self,
        name: IdentId<'db>,
    ) -> Option<LocalBinding<'db>> {
        let cur_block = self.current_block_idx();
        let mut node_id = self.current_var_node;
        loop {
            let node = &self.var_nodes[node_id.0 as usize];
            if node.block_idx != cur_block {
                return None;
            }
            if let Some((bname, _, binding)) = node.binding
                && bname == name
            {
                return Some(binding);
            }
            node_id = node.parent?;
        }
    }

    pub(super) fn take_deferred_tasks(&mut self) -> Vec<super::scheduler::ScheduledTask<'db>> {
        self.scheduler.take_all_remaining()
    }
}

impl<'db> TyChecker<'db> {
    pub(super) fn seed_effect_witnesses(&mut self) {
        match self.env.owner {
            BodyOwner::Func(func, mode) => self.seed_func_effect_witnesses(func, mode),
            BodyOwner::Const(const_) => self.seed_const_effect_witnesses(const_),
            BodyOwner::ModGenerate { mod_, .. } => self.seed_mod_generate_effect_witnesses(mod_),
            BodyOwner::AnonConstBody { body, .. } => {
                if let Some(ItemKind::Const(const_)) = body.scope().parent_item(self.db)
                    && const_.body(self.db).to_opt() == Some(body)
                {
                    self.seed_const_effect_witnesses(const_);
                }
            }
            BodyOwner::Closure { .. } => {}
            BodyOwner::ContractInit { .. } | BodyOwner::ContractRecvArm { .. } => {
                self.seed_contract_effect_witnesses();
            }
        }
    }

    fn seed_const_effect_witnesses(&mut self, const_: Const<'db>) {
        self.seed_site_effect_witnesses(EffectParamSite::Const(const_), const_.scope());
    }

    fn seed_mod_generate_effect_witnesses(&mut self, mod_: Mod<'db>) {
        let parent_scope = mod_.scope().parent(self.db).unwrap_or_else(|| mod_.scope());
        self.seed_site_effect_witnesses(EffectParamSite::ModGenerate(mod_), parent_scope);
    }

    fn seed_site_effect_witnesses(&mut self, site: EffectParamSite<'db>, scope: ScopeId<'db>) {
        let assumptions = self.env.base_assumptions();

        for binding in crate::core::semantic::effect_requirements_for_site(self.db, site) {
            if !matches!(
                binding.key.kind(),
                EffectKeyKind::Type | EffectKeyKind::Trait
            ) {
                continue;
            }

            let idx = binding.binding_idx as usize;
            let Some(resolved_binding) = self.env.resolved_effect_binding(site, idx) else {
                continue;
            };
            let local_binding = LocalBinding::effect_param(&resolved_binding);
            let provided = ProvidedEffect {
                origin: EffectOrigin::Param(local_binding),
                ty: EffectEnvView::new(site)
                    .visible_effect_binding_ty(self.db, idx)
                    .unwrap_or_else(|| self.env.lookup_binding_ty(&local_binding)),
                is_mut: local_binding.is_mut(),
            };

            if let Some(req) = EffectRequirementDecl::from_effect_requirement(self.db, &binding)
                && let Some(forwarder) =
                    seed_forwarder_from_requirement(self, &req, provided, scope, assumptions)
            {
                self.env
                    .effect_env_mut()
                    .insert_forwarder(self.db, forwarder, scope, assumptions);
            }
        }
    }

    fn seed_func_effect_witnesses(&mut self, func: Func<'db>, mode: Option<BorrowKind>) {
        let assumptions = self.env.base_assumptions();
        let site = EffectParamSite::Func(func, mode);
        let mut forwarders: Vec<EffectForwarder<'db, ProvidedEffect<'db>>> = Vec::new();

        for binding in func.effect_requirements(self.db, mode) {
            if !matches!(
                binding.key.kind(),
                EffectKeyKind::Type | EffectKeyKind::Trait
            ) {
                continue;
            }

            let idx = binding.binding_idx as usize;
            let resolved_binding = self
                .env
                .resolved_effect_binding(site, idx)
                .unwrap_or_else(|| panic!("missing provider binding for effect at index {idx}"));
            let local_binding = LocalBinding::effect_param(&resolved_binding);
            let provided = ProvidedEffect {
                origin: EffectOrigin::Param(local_binding),
                ty: EffectEnvView::new(site)
                    .visible_effect_binding_ty(self.db, idx)
                    .unwrap_or_else(|| self.env.lookup_binding_ty(&local_binding)),
                is_mut: local_binding.is_mut(),
            };

            if let Some(req) = EffectRequirementDecl::from_effect_requirement(self.db, binding)
                && let Some(forwarder) =
                    seed_forwarder_from_requirement(self, &req, provided, func.scope(), assumptions)
            {
                forwarders.push(forwarder);
            }
        }

        let declared_len = forwarders.len();
        for component in self.env.row_components().to_vec() {
            let local_binding = LocalBinding::effect_param(&component);
            let provided = ProvidedEffect {
                origin: EffectOrigin::Param(local_binding),
                ty: self.env.lookup_binding_ty(&local_binding),
                is_mut: local_binding.is_mut(),
            };
            if let Some(req) =
                EffectRequirementDecl::from_effect_requirement(self.db, &component.requirement)
                && let Some(forwarder) =
                    seed_forwarder_from_requirement(self, &req, provided, func.scope(), assumptions)
            {
                if let Some(existing) = forwarders[declared_len..]
                    .iter_mut()
                    .find(|existing| existing.key == forwarder.key)
                {
                    if !existing.provider.is_mut && forwarder.provider.is_mut {
                        *existing = forwarder;
                    }
                } else {
                    forwarders.push(forwarder);
                }
            }
        }

        for forwarder in forwarders {
            self.env.effect_env_mut().insert_forwarder(
                self.db,
                forwarder,
                func.scope(),
                assumptions,
            );
        }
    }

    fn seed_contract_effect_witnesses(&mut self) {
        let Some((_contract, view)) = self.env.contract_effect_env_view() else {
            return;
        };

        let assumptions = self.env.base_assumptions();
        for binding in view.requirements(self.db) {
            let Some(req) = EffectRequirementDecl::from_effect_requirement(self.db, &binding)
            else {
                continue;
            };
            let Some(provider) = self.contract_effect_provider(&binding) else {
                continue;
            };
            self.seed_constrained_contract_requirement_witness(
                &req,
                provider,
                self.env.effect_binding_scope(binding.binding_site),
                assumptions,
            );
        }
    }

    fn contract_effect_provider(
        &self,
        binding: &EffectRequirement<'db>,
    ) -> Option<ProvidedEffect<'db>> {
        let idx = binding.binding_idx as usize;
        let resolved_binding = self
            .env
            .resolved_effect_binding(binding.binding_site, idx)?;
        let local_binding = LocalBinding::effect_param(&resolved_binding);
        Some(ProvidedEffect {
            origin: EffectOrigin::Param(local_binding),
            ty: EffectEnvView::new(binding.binding_site)
                .visible_effect_binding_ty(self.db, idx)
                .unwrap_or_else(|| self.env.lookup_binding_ty(&local_binding)),
            is_mut: binding.is_mut,
        })
    }

    fn seed_constrained_contract_requirement_witness(
        &mut self,
        req: &EffectRequirementDecl<'db>,
        provider: ProvidedEffect<'db>,
        scope: ScopeId<'db>,
        assumptions: PredicateListId<'db>,
    ) -> bool {
        let snapshot = self.snapshot_state();
        let pattern = build_pattern_from_requirement_decl(self.db, req, scope, assumptions);
        let Some(key_path) = req.key_ty.as_path(self.db) else {
            self.rollback_state(snapshot);
            return false;
        };
        let span = provider.origin.span(self.db, self.body());
        let Some((witness, commit)) = self
            .build_keyed_witness_from_pattern_in_scope(
                pattern,
                key_path,
                provider,
                span,
                super::expr::KeyedWitnessBuildOptions {
                    scope: super::expr::KeyedWitnessBuildScope { scope, assumptions },
                    emit_diag: false,
                    mode: super::expr::WitnessBuildMode::SeededRequirement,
                },
            )
            .ok()
        else {
            self.rollback_state(snapshot);
            return false;
        };
        if !self.apply_effect_commit_plan(commit) {
            self.rollback_state(snapshot);
            return false;
        }
        self.commit_state(snapshot);
        self.env
            .effect_env_mut()
            .insert_witness(self.db, witness, scope, assumptions);
        true
    }
}

pub(super) struct BlockEnv<'db> {
    #[allow(dead_code)]
    pub(super) scope: ScopeId<'db>,
    #[allow(dead_code)]
    pub(super) owns_scope: bool,
    pub(super) vars: FxHashMap<IdentId<'db>, Vec<(Option<usize>, LocalBinding<'db>)>>,
    #[allow(dead_code)]
    idx: usize,
    prev_var_node: VarNodeId,
}

impl<'db> BlockEnv<'db> {
    #[allow(dead_code)]
    pub(super) fn lookup_var(&self, var: IdentId<'db>) -> Option<LocalBinding<'db>> {
        self.vars
            .get(&var)
            .and_then(|entries| entries.last().map(|(_, b)| *b))
    }

    #[allow(dead_code)]
    pub(super) fn lookup_var_for_frame(
        &self,
        var: IdentId<'db>,
        ref_frame: Option<usize>,
    ) -> Option<LocalBinding<'db>> {
        self.vars
            .get(&var)?
            .iter()
            .rev()
            .find_map(|&(bind_frame, binding)| {
                let compatible = match (ref_frame, bind_frame) {
                    (Some(r), Some(b)) => r == b,
                    _ => true,
                };
                compatible.then_some(binding)
            })
    }

    fn new(scope: ScopeId<'db>, idx: usize, owns_scope: bool, prev_var_node: VarNodeId) -> Self {
        Self {
            scope,
            owns_scope,
            vars: FxHashMap::default(),
            idx,
            prev_var_node,
        }
    }

    fn register_var(
        &mut self,
        name: IdentId<'db>,
        frame_id: Option<usize>,
        var: LocalBinding<'db>,
    ) {
        self.vars.entry(name).or_default().push((frame_id, var));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SalsaValue)]
pub enum EffectParamSite<'db> {
    /// A function's effects, at the mode of the body that binds them (`None`
    /// for a function without one).
    Func(Func<'db>, Option<BorrowKind>),
    /// A `const` item's effects (e.g., `const X: T uses (Reflect) = ...`).
    Const(Const<'db>),
    /// Implicit compile-time effects (`CompileTime`, `Reflect`, `Assets`) for
    /// an expression-bodied generated module (`mod name = <expr>`).
    ModGenerate(Mod<'db>),
    Contract(Contract<'db>),
    ContractInit {
        contract: Contract<'db>,
    },
    ContractRecvArm {
        contract: Contract<'db>,
        recv_idx: u32,
        arm_idx: u32,
    },
    /// A closure's row: the effects its body uses that its own `with`
    /// blocks do not provide.
    Closure(ClosureDef<'db>),
}

impl<'db> EffectParamSite<'db> {
    /// The site naming effect slot `idx` of this one, as a provider source:
    /// both bodies of a `mut?` function share a slot whose effect is not
    /// `mut?`, so that what they pass it to is the same instance.
    pub fn slot_site(self, db: &'db dyn HirAnalysisDb, idx: u32) -> Self {
        match self {
            Self::Func(func, Some(_))
                if func
                    .effects(db)
                    .data(db)
                    .get(idx as usize)
                    .is_none_or(|effect| effect.mode != ModeMarker::MaybeMut) =>
            {
                Self::Func(func, None)
            }
            site => site,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SalsaValue)]
pub enum ParamSite<'db> {
    Func(Func<'db>),
    ContractInit(Contract<'db>),
    /// A closure's parameter.
    Closure(ClosureDef<'db>),
    /// A closure body's environment: the closure value, its `self`.
    ClosureEnv(ClosureDef<'db>),
    /// Effect param that resolves to a contract field.
    EffectField(EffectParamSite<'db>),
}

fn param_span<'db>(
    db: &'db dyn HirAnalysisDb,
    site: ParamSite<'db>,
    idx: usize,
) -> DynLazySpan<'db> {
    match site {
        ParamSite::Func(func) => func.span().params().param(idx).name().into(),
        ParamSite::ContractInit(contract) => contract
            .span()
            .init_block()
            .params()
            .param(idx)
            .name()
            .into(),
        ParamSite::Closure(def) => def
            .expr
            .span(def.body)
            .into_closure_expr()
            .params()
            .param(idx)
            .name()
            .into(),
        ParamSite::ClosureEnv(def) => def.expr.span(def.body).into(),
        ParamSite::EffectField(effect_site) => effect_param_span(db, effect_site, idx),
    }
}

fn param_name<'db>(
    db: &'db dyn HirAnalysisDb,
    site: ParamSite<'db>,
    idx: usize,
) -> Option<IdentId<'db>> {
    match site {
        ParamSite::ClosureEnv(_) => Some(IdentId::make_self(db)),
        ParamSite::EffectField(effect_site) => effect_param_name(db, effect_site, idx),
        _ => hir_param(db, site, idx)?.name(),
    }
}

/// The shape of `binding` among `products` if it is a product parameter's,
/// the product its body destructures, or among `parts` if it binds an opaque
/// part of one whole.
pub(super) fn param_product<'a, 'db>(
    products: &'a [(ParamSite<'db>, usize, Shape<'db>)],
    parts: &'a [(PatId, Shape<'db>)],
    binding: &LocalBinding<'db>,
) -> Option<&'a Shape<'db>> {
    match binding {
        LocalBinding::Param { site, idx, .. } => {
            products.iter().find_map(|(param_site, param, product)| {
                (param_site == site && param == idx).then_some(product)
            })
        }
        LocalBinding::Local { pat, .. } => parts
            .iter()
            .find_map(|(part, shape)| (part == pat).then_some(shape)),
        LocalBinding::ParamPart { .. } | LocalBinding::EffectParam { .. } => None,
    }
}

/// The inputs a call passes parameter `idx` of `site`, a product of shape
/// `product`: one for each of its parts.
pub(super) fn product_inputs<'db>(
    db: &'db dyn HirAnalysisDb,
    site: ParamSite<'db>,
    idx: usize,
    product: &Shape<'db>,
) -> impl Iterator<Item = LocalBinding<'db>> {
    product
        .leaves(db)
        .into_iter()
        .zip(0..)
        .map(move |((access, ty), part)| LocalBinding::ParamPart {
            site,
            idx,
            part,
            access,
            ty,
        })
}

/// The bindings of a function's parameters at a mode.
#[derive(Default)]
pub(super) struct FuncParamBindings<'db> {
    /// One per parameter: a product parameter's is the product its body
    /// destructures.
    pub(super) params: Vec<LocalBinding<'db>>,
    /// The inputs a call passes the function: each parameter, or each part
    /// of a product parameter.
    pub(super) inputs: Vec<LocalBinding<'db>>,
    /// The shapes of the product parameters, by site and index.
    pub(super) products: Vec<(ParamSite<'db>, usize, Shape<'db>)>,
}

/// The bindings of `func`'s parameters where it is used at `mode`.
pub(super) fn func_param_bindings<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
    mode: Option<BorrowKind>,
) -> FuncParamBindings<'db> {
    let arg_tys = func.arg_tys(db);
    let site = ParamSite::Func(func);
    let mut bindings = FuncParamBindings::default();
    for (idx, view) in func.params(db).enumerate() {
        let mut ty = *arg_tys
            .get(idx)
            .map_or(&TyId::invalid(db, InvalidCause::ParseError), |b| {
                b.skip_binder()
            });
        if !ty.is_star_kind(db) {
            ty = TyId::invalid(db, InvalidCause::Other);
        }
        // A shape whose impl is known is the parts it lists (`Self::Step` in
        // an impl).
        let product = view
            .product(db, mode)
            .map(|product| normalize_ty(db, product.clone(), func.scope(), func.assumptions(db)));
        // A product parameter's binding owns the carriers of its parts.
        let param = LocalBinding::Param {
            site,
            idx,
            mode: if product.is_some() {
                FuncParamMode::Own
            } else {
                view.mode_at(db, mode)
            },
            ty,
            is_mut: view.is_mut(db),
        };
        bindings.params.push(param);
        match product {
            Some(product) => {
                bindings
                    .inputs
                    .extend(product_inputs(db, site, idx, &product));
                bindings.products.push((site, idx, product));
            }
            // A spread's inputs are an instance's: those its shape lists.
            None if view.hir(db).is_some_and(FuncParam::is_spread) => {}
            None => bindings.inputs.push(param),
        }
    }
    bindings
}

/// The declaration of parameter `idx` of `site`: a function's, a contract
/// `init`'s or a closure's.
pub(crate) fn hir_param<'db>(
    db: &'db dyn HirAnalysisDb,
    site: ParamSite<'db>,
    idx: usize,
) -> Option<&'db FuncParam<'db>> {
    let params = match site {
        ParamSite::Func(func) => return func.params(db).nth(idx)?.hir(db),
        ParamSite::ContractInit(contract) => contract.init(db)?.params(db),
        ParamSite::Closure(def) => match def.expr.data(db, def.body) {
            Partial::Present(Expr::Closure { params, .. }) => *params,
            _ => return None,
        },
        ParamSite::ClosureEnv(_) | ParamSite::EffectField(_) => return None,
    };
    params.data(db).get(idx)
}

fn effect_param_name<'db>(
    db: &'db dyn HirAnalysisDb,
    site: EffectParamSite<'db>,
    idx: usize,
) -> Option<IdentId<'db>> {
    match site {
        EffectParamSite::Func(func, _) => func.effect_params(db).nth(idx).and_then(|p| p.name(db)),
        EffectParamSite::Const(const_) => const_.effects(db).data(db).get(idx).and_then(|p| p.name),
        EffectParamSite::ModGenerate(_) => None,
        EffectParamSite::Contract(contract) => {
            contract.effects(db).data(db).get(idx).and_then(|p| p.name)
        }
        EffectParamSite::ContractInit { contract } => contract
            .init(db)?
            .effects(db)
            .data(db)
            .get(idx)
            .and_then(|p| p.name),
        EffectParamSite::ContractRecvArm {
            contract,
            recv_idx,
            arm_idx,
        } => contract
            .recv_arm(db, recv_idx as usize, arm_idx as usize)?
            .effects
            .data(db)
            .get(idx)
            .and_then(|p| p.name),
        EffectParamSite::Closure(def) => closure_effect_requirements(db, def)
            .get(idx)
            .map(|requirement| requirement.binding_name),
    }
}

pub(super) fn effect_param_span<'db>(
    db: &'db dyn HirAnalysisDb,
    site: EffectParamSite<'db>,
    idx: usize,
) -> DynLazySpan<'db> {
    match site {
        EffectParamSite::Func(func, _) => func
            .span()
            .effects()
            .param_idx(func.effect_origin(db, idx))
            .into(),
        EffectParamSite::Const(const_) => const_.span().effects().param_idx(idx).into(),
        EffectParamSite::ModGenerate(mod_) => mod_.span().into(),
        EffectParamSite::Contract(contract) => contract.span().effects().param_idx(idx).into(),
        EffectParamSite::ContractInit { contract } => {
            contract.span().init_block().effects().param_idx(idx).into()
        }
        EffectParamSite::ContractRecvArm {
            contract,
            recv_idx,
            arm_idx,
        } => contract
            .span()
            .recv(recv_idx as usize)
            .arms()
            .arm(arm_idx as usize)
            .effects()
            .param_idx(idx)
            .into(),
        EffectParamSite::Closure(def) => def.expr.span(def.body).into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ProvidedEffect<'db> {
    pub origin: EffectOrigin<'db>,
    pub ty: TyId<'db>,
    pub is_mut: bool,
}

impl<'db> ProvidedEffect<'db> {
    /// The binding the provider is, if it is one.
    pub(super) fn binding(self) -> Option<LocalBinding<'db>> {
        match self.origin {
            EffectOrigin::Param(binding) => Some(binding),
            EffectOrigin::With { binding, .. } => binding,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum EffectOrigin<'db> {
    /// An effect binding of the body.
    Param(LocalBinding<'db>),
    /// A `with` value, and the binding it names, if it names one.
    With {
        value_expr: ExprId,
        binding: Option<LocalBinding<'db>>,
    },
}

impl<'db> EffectOrigin<'db> {
    /// Where the effect is given: a `with` value or an effect parameter.
    pub(super) fn span(self, db: &'db dyn HirAnalysisDb, body: Body<'db>) -> DynLazySpan<'db> {
        match self {
            Self::Param(binding) => binding.def_span_in_body(db, body),
            Self::With { value_expr, .. } => value_expr.span(body).into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, SalsaValue)]
pub struct ExprProp<'db> {
    pub ty: TyId<'db>,
    /// Whether the place this expression names is writable.
    pub is_mut: bool,
    pub binding: Option<LocalBinding<'db>>,
    pub borrow_provider: Option<AddressSpace>,
    pub path_read_semantics: Option<PathReadSemantics>,
    /// The accesses this expression grants: `Access` for `ref p`/`mut p`,
    /// the instantiated return shape for a projection call. `None` for a
    /// value or a place.
    pub shape: Option<Shape<'db>>,
}

impl<'db> ExprProp<'db> {
    pub(super) fn new(ty: TyId<'db>, is_mut: bool) -> Self {
        Self {
            ty,
            is_mut,
            binding: None,
            borrow_provider: None,
            path_read_semantics: None,
            shape: None,
        }
    }

    pub(super) fn invalid(db: &'db dyn HirAnalysisDb) -> Self {
        Self::new(TyId::invalid(db, InvalidCause::Other), true)
    }

    /// The kind of the single access this expression grants, if it is an
    /// access (`ref p`, `mut p`, or a call to a projection returning
    /// `ref T`/`mut T`).
    pub fn access(&self) -> Option<BorrowKind> {
        match self.shape {
            Some(Shape::Access(kind, _)) => Some(kind),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SalsaValue)]
pub enum PathReadSemantics {
    ReuseLocal,
    ForwardInterface,
    MaterializeValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SalsaValue)]
pub enum LocalBinding<'db> {
    Local {
        pat: PatId,
        is_mut: bool,
    },
    Param {
        site: ParamSite<'db>,
        idx: usize,
        mode: FuncParamMode,
        ty: TyId<'db>,
        is_mut: bool,
    },
    /// A part of a product parameter (`_ (i, x): (own usize, ref T)`), which
    /// a call passes as an input of its own: the `part`th leaf of parameter
    /// `idx`'s shape, an `access` of the caller's place, or owned.
    ParamPart {
        site: ParamSite<'db>,
        idx: usize,
        part: u16,
        access: Option<BorrowKind>,
        ty: TyId<'db>,
    },
    EffectParam {
        site: EffectParamSite<'db>,
        idx: usize,
        binding_name: IdentId<'db>,
        provider_idx: u32,
        is_mut: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SalsaValue)]
pub enum PatBindingMode {
    ByValue,
    /// The binding is a named access to a place, open until its last use,
    /// with the effect authority of the place it names (`binding_has_authority`).
    Access {
        kind: BorrowKind,
        authority: bool,
    },
}

/// How a binding refers to its value: an owned value has no access; a view
/// parameter reads the caller's place; `ref`/`mut` bindings and `mut`
/// parameters are accesses of their kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SalsaValue)]
pub enum BindingAccess {
    View,
    Ref,
    Mut,
}

impl BindingAccess {
    pub fn is_mut(self) -> bool {
        self == Self::Mut
    }
}

pub(crate) fn binding_access<'db>(
    binding: &LocalBinding<'db>,
    pat_mode: impl FnOnce(PatId) -> Option<PatBindingMode>,
) -> Option<BindingAccess> {
    match binding {
        LocalBinding::Local { pat, .. } => match pat_mode(*pat)? {
            PatBindingMode::ByValue => None,
            PatBindingMode::Access {
                kind: BorrowKind::Ref,
                ..
            } => Some(BindingAccess::Ref),
            PatBindingMode::Access {
                kind: BorrowKind::Mut,
                ..
            } => Some(BindingAccess::Mut),
        },
        LocalBinding::Param { mode, .. } => match mode {
            FuncParamMode::View => Some(BindingAccess::View),
            FuncParamMode::Mut => Some(BindingAccess::Mut),
            FuncParamMode::Own => None,
        },
        LocalBinding::ParamPart { access, .. } => access.map(|access| match access {
            BorrowKind::Ref => BindingAccess::Ref,
            BorrowKind::Mut => BindingAccess::Mut,
        }),
        LocalBinding::EffectParam { .. } => None,
    }
}

/// Whether a place rooted in `binding` lies in an effect provider, and so
/// carries its authority: an effect binding, or an access to such a place.
/// A data parameter carries none: its caller's place may be a copy.
pub(crate) fn binding_has_authority<'db>(
    binding: &LocalBinding<'db>,
    pat_mode: impl FnOnce(PatId) -> Option<PatBindingMode>,
) -> bool {
    match binding {
        LocalBinding::EffectParam { .. }
        | LocalBinding::Param {
            site: ParamSite::EffectField(_),
            ..
        } => true,
        LocalBinding::Param { .. } | LocalBinding::ParamPart { .. } => false,
        LocalBinding::Local { pat, .. } => matches!(
            pat_mode(*pat),
            Some(PatBindingMode::Access {
                authority: true,
                ..
            })
        ),
    }
}

impl<'db> LocalBinding<'db> {
    pub(super) fn local(pat: PatId, is_mut: bool) -> Self {
        Self::Local { pat, is_mut }
    }

    pub fn is_mut(&self) -> bool {
        match self {
            LocalBinding::Local { is_mut, .. }
            | LocalBinding::Param { is_mut, .. }
            | LocalBinding::EffectParam { is_mut, .. } => *is_mut,
            LocalBinding::ParamPart { .. } => false,
        }
    }

    pub fn callable_input_origin(self, db: &'db dyn HirAnalysisDb) -> Option<CallableInputOrigin> {
        match self {
            Self::Param {
                site: ParamSite::Func(func),
                idx,
                ..
            } => Some(if func.is_method(db) && idx == 0 {
                CallableInputOrigin::Receiver
            } else {
                CallableInputOrigin::ValueParam(idx)
            }),
            Self::Param {
                site: ParamSite::EffectField(_),
                idx,
                ..
            }
            | Self::EffectParam { idx, .. } => Some(CallableInputOrigin::Effect(idx)),
            // A part is never named: the product it is a part of is what
            // the body reads.
            Self::Local { .. }
            | Self::ParamPart { .. }
            | Self::Param {
                site: ParamSite::ContractInit(_) | ParamSite::Closure(_) | ParamSite::ClosureEnv(_),
                ..
            } => None,
        }
    }

    /// The first parameter of a closure body: the closure value itself, its
    /// environment of captures, viewed or `mut` as the callable trait's
    /// receiver is. The body's lowering and its callers must agree on it, so
    /// it is constructed only here.
    pub fn closure_env(
        db: &'db dyn HirAnalysisDb,
        closure: ClosureTy<'db>,
        receiver: FuncParamMode,
    ) -> Self {
        Self::Param {
            site: ParamSite::ClosureEnv(closure.def(db)),
            idx: 0,
            mode: receiver,
            ty: TyId::closure(db, closure),
            is_mut: false,
        }
    }

    pub(crate) fn effect_param(binding: &ResolvedEffectBindingInfo<'db>) -> Self {
        Self::effect(&binding.requirement, binding.provider.provider_idx)
    }

    /// The binding of `requirement`, provided by `provider_idx`. A closure's
    /// effects are mutable bindings whatever its row requires, which its
    /// body's uses decide only once they are all checked.
    pub(crate) fn effect(requirement: &EffectRequirement<'db>, provider_idx: u32) -> Self {
        let site = requirement.binding_site;
        Self::EffectParam {
            site,
            idx: requirement.binding_idx as usize,
            binding_name: requirement.binding_name,
            provider_idx,
            is_mut: requirement.is_mut || matches!(site, EffectParamSite::Closure(_)),
        }
    }

    pub(super) fn binding_name(&self, env: &TyCheckEnv<'db>) -> IdentId<'db> {
        match self {
            Self::Local { pat, .. } => {
                let hir_db = env.db;
                let Partial::Present(Pat::Path(Partial::Present(path), ..)) =
                    pat.data(hir_db, env.body())
                else {
                    unreachable!();
                };
                path.ident(hir_db).unwrap()
            }

            Self::Param {
                site: ParamSite::EffectField(effect_site),
                idx,
                ..
            } => env
                .semantic_effect_requirement(*effect_site, *idx)
                .map(|binding| binding.binding_name)
                .or_else(|| param_name(env.db, ParamSite::EffectField(*effect_site), *idx))
                .unwrap_or_else(|| IdentId::new(env.db, "_".to_string())),
            Self::Param { site, idx, .. } | Self::ParamPart { site, idx, .. } => {
                param_name(env.db, *site, *idx)
                    .unwrap_or_else(|| IdentId::new(env.db, "_".to_string()))
            }
            Self::EffectParam { binding_name, .. } => *binding_name,
        }
    }

    pub(super) fn def_span(&self, env: &TyCheckEnv<'db>) -> DynLazySpan<'db> {
        match self {
            LocalBinding::Local { pat, .. } => pat.span(env.body).into(),
            LocalBinding::Param { site, idx, .. } | LocalBinding::ParamPart { site, idx, .. } => {
                param_span(env.db, *site, *idx)
            }
            LocalBinding::EffectParam { site, idx, .. } => effect_param_span(env.db, *site, *idx),
        }
    }

    /// Get the definition span for this binding, given the body and function directly.
    ///
    /// This is used by `TypedBody::expr_binding_def_span` to get the definition
    /// span without needing a full `TyCheckEnv`.
    pub(super) fn def_span_with(
        &self,
        db: &'db dyn HirAnalysisDb,
        body: Body<'db>,
        _func: Func<'db>,
    ) -> DynLazySpan<'db> {
        self.def_span_in_body(db, body)
    }

    /// Get the definition span for this binding given just the body.
    pub(crate) fn def_span_in_body(
        &self,
        db: &'db dyn HirAnalysisDb,
        body: Body<'db>,
    ) -> DynLazySpan<'db> {
        match self {
            LocalBinding::Local { pat, .. } => pat.span(body).into(),
            LocalBinding::Param { site, idx, .. } | LocalBinding::ParamPart { site, idx, .. } => {
                param_span(db, *site, *idx)
            }
            LocalBinding::EffectParam { site, idx, .. } => effect_param_span(db, *site, *idx),
        }
    }
}

pub(super) struct Prober<'db, 'a> {
    pending: Option<crate::analysis::ty::trait_resolution::PendingReason>,
    table: &'a mut UnificationTable<'db>,
    scope: ScopeId<'db>,
}

impl<'db, 'a> Prober<'db, 'a> {
    pub(super) fn new(table: &'a mut UnificationTable<'db>, scope: ScopeId<'db>) -> Self {
        Self {
            table,
            scope,
            pending: None,
        }
    }
}

/// The type a string literal of `min_len` bytes takes when nothing else decides
/// it: its inline `String`, or a `DynString` if its fallback says so.
pub(super) fn string_literal_default_ty<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    min_len: usize,
    fallback: StringFallback,
) -> TyId<'db> {
    match fallback {
        StringFallback::Dynamic => resolve_lib_type_path(db, scope, "core::abi::DynString")
            .unwrap_or_else(|| TyId::string_with_len(db, min_len)),
        StringFallback::Fixed => TyId::string_with_len(db, min_len),
    }
}

impl<'db> TyFolder<'db> for Prober<'db, '_> {
    fn fold_ty(&mut self, db: &'db dyn HirAnalysisDb, ty: TyId<'db>) -> TyId<'db> {
        let ty = self.table.fold_ty(db, ty);
        if let TyData::Invalid(crate::analysis::ty::ty_def::InvalidCause::PendingDependency(
            reason,
            _,
        )) = ty.data(db)
        {
            self.pending.get_or_insert(*reason);
        }
        if let TyData::ConstTy(const_ty) = ty.data(db)
            && let ConstTyData::TyVar(var, len_ty) = const_ty.data(db)
            && let Some(TyVarSort::StringLen { min_len }) = self.table.unbound_sort(var.key)
        {
            let len = const_ty_from_sem_const(db, int_const(db, *len_ty, BigInt::from(min_len)));
            return TyId::const_ty(db, len);
        }
        let TyData::TyVar(var) = ty.data(db) else {
            return ty.super_fold_with(db, self);
        };

        // A variable only `!` has met is `!`.
        if var.sort == TyVarSort::Diverging {
            return TyId::never(db);
        }

        // String type variable fallback.
        if let TyVarSort::String { min_len, fallback } = var.sort {
            string_literal_default_ty(db, self.scope, min_len, fallback)
        } else {
            ty.super_fold_with(db, self)
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct VarNodeId(pub(super) u32);

#[derive(Clone, Copy, Debug)]
pub(super) struct VarNode<'db> {
    pub(super) parent: Option<VarNodeId>,
    pub(super) scope: ScopeId<'db>,
    pub(super) owns_scope: bool,
    pub(super) block_idx: usize,
    pub(super) binding: Option<(IdentId<'db>, Option<usize>, LocalBinding<'db>)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct SiteId(pub(super) u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum CallRegion<'db> {
    Body,
    Lexical(ClosureDef<'db>),
    Arguments(ClosureDef<'db>),
    #[allow(dead_code)]
    Extending(ClosureDef<'db>),
}

impl<'db> CallRegion<'db> {
    pub(super) fn closure(self) -> Option<ClosureDef<'db>> {
        match self {
            Self::Body => None,
            Self::Lexical(def) | Self::Arguments(def) | Self::Extending(def) => Some(def),
        }
    }
}

/// Persistent cactus-stack node capturing complete lexical authority at an AST
/// site (4-byte `SiteId`).
#[derive(Clone, Debug)]
pub(super) struct LexicalSite<'db> {
    #[allow(dead_code)]
    pub(super) parent: Option<SiteId>,
    pub(super) scope: ScopeId<'db>,
    #[allow(dead_code)]
    pub(super) quote_origin: Option<crate::hir_def::QuotedPathOrigin<'db>>,
    pub(super) var_node: VarNodeId,
    pub(super) effect_frame: Option<keyed_effect_env::EffectFrameNodeId>,
    pub(super) closure_region: CallRegion<'db>,
    pub(super) enclosing_expr: Option<ExprId>,
    pub(super) expected_return: TyId<'db>,
    pub(super) projection_shape: Option<Shape<'db>>,
    pub(super) explicit_yields: bool,
    pub(super) loop_target: Option<StmtId>,
    pub(super) overflow: crate::analysis::semantic::Overflow,
    #[allow(dead_code)]
    pub(super) in_unsafe: bool,
}

pub(super) struct SavedLexicalEnv<'db> {
    prev_var_node: VarNodeId,
    prev_scope_override: Option<(VarNodeId, ScopeId<'db>)>,
    prev_expr_stack_len: usize,
    swapped_closure_env: Option<ClosureDef<'db>>,
    prev_resumed: Option<(CallRegion<'db>, keyed_effect_env::EffectEnv<'db>)>,
    prev_loop_stack: Vec<StmtId>,
    reopened_frames: bool,
    saved_with_frames: Option<Option<keyed_effect_env::EffectFrameNodeId>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ContextNeed {
    ContextIndependent,
    NeedsCallbackShape,
    NeedsLiteralBytesHint,
    NeedsTypeValueHint,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum ArgSlot {
    Unchecked {
        expr: ExprId,
        site: SiteId,
        need: ContextNeed,
    },
    Checked {
        expr: ExprId,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum EntailedArgContext<'db> {
    Callback(ClosureExpectation<'db>),
    TypeValue(TyId<'db>),
    LiteralBytes(TyId<'db>),
}

#[derive(Debug, Clone)]
pub(super) struct PendingMethod<'db> {
    pub expr: crate::core::hir_def::ExprId,
    pub recv_ty: TyId<'db>,
    pub method_name: crate::core::hir_def::IdentId<'db>,
    pub candidates: Vec<PendingMethodCandidate<'db>>,
    pub arg_slots: Vec<ArgSlot>,
    pub span: DynLazySpan<'db>,
    pub site: SiteId,
}

/// A call or loop whose callee has a row inference can't yet expand, such as
/// one of `S<P>` with `P` an open string literal. Its effects resolve once
/// the row's instance is known, at its call site.
#[derive(Debug, Clone)]
pub(super) struct PendingEffects {
    pub target: PendingEffectsTarget,
    pub site: SiteId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum PendingEffectsTarget {
    Call(ExprId),
    Loop(StmtId),
}

/// Where a call is checked, replaced by [`LexicalSite`].
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(super) struct CallSite<'db> {
    _unused: std::marker::PhantomData<&'db ()>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PendingMethodCandidate<'db> {
    pub refinements: Option<crate::analysis::ty::canonical::KindRefinements<'db>>,
    pub inst: TraitInstId<'db>,
    pub method: Func<'db>,
    pub needs_confirmation: bool,
    pub pending: Option<crate::analysis::ty::trait_resolution::PendingReason>,
    /// Its `Self` is an open string literal: it fits only a type that
    /// implements the trait.
    pub literal_self: bool,
}

/// `-inner`, at `expr`, on an integer whose type is not yet known.
#[derive(Debug, Clone, Copy)]
pub(super) struct PendingNegation {
    pub expr: ExprId,
    pub inner: ExprId,
}

#[derive(Debug, Clone)]
pub(super) struct PendingIndex<'db> {
    pub expr: ExprId,
    pub lhs: ExprId,
    pub rhs: ExprId,
    pub rhs_slot: ArgSlot,
    pub result_ty: TyId<'db>,
    pub site: SiteId,
}

#[derive(Debug, Clone)]
pub(super) struct PendingField<'db> {
    pub expr: ExprId,
    pub lhs: ExprId,
    pub field: crate::hir_def::FieldIndex<'db>,
    pub result_ty: TyId<'db>,
    pub site: SiteId,
}

#[derive(Debug, Clone)]
pub(super) struct PendingLateMethod<'db> {
    pub expr: ExprId,
    pub receiver: ExprId,
    pub method_name: IdentId<'db>,
    pub generic_args: crate::hir_def::GenericArgListId<'db>,
    pub arg_slots: Vec<ArgSlot>,
    pub result_ty: TyId<'db>,
    pub expected: TyId<'db>,
    pub site: SiteId,
}

#[derive(Debug, Clone)]
pub(super) struct PendingValueCall<'db> {
    pub expr: ExprId,
    pub callee: ExprId,
    pub arg_slots: Vec<ArgSlot>,
    pub result_ty: TyId<'db>,
    pub site: SiteId,
}

#[derive(Debug, Clone)]
pub(super) struct PendingTry<'db> {
    pub expr: ExprId,
    pub inner: ExprId,
    pub result_ty: TyId<'db>,
    pub site: SiteId,
}

#[derive(Debug, Clone)]
pub(super) struct PendingBinary<'db> {
    pub expr: ExprId,
    pub lhs: ExprId,
    pub rhs: ExprId,
    pub op: crate::hir_def::BinOp,
    pub result_ty: TyId<'db>,
    pub site: SiteId,
}

#[derive(Debug, Clone)]
pub(super) struct PendingUnary<'db> {
    pub expr: ExprId,
    pub inner: ExprId,
    pub op: crate::hir_def::UnOp,
    pub result_ty: TyId<'db>,
    pub site: SiteId,
}

#[derive(Debug, Clone)]
pub(super) struct PendingCast<'db> {
    pub expr: ExprId,
    pub inner: ExprId,
    pub target_ty: TyId<'db>,
    pub result_ty: TyId<'db>,
    pub site: SiteId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MutDemandKind {
    Borrow,
    Assign,
}

#[derive(Debug, Clone)]
pub(super) struct PendingMutDemand<'db> {
    pub expr: ExprId,
    pub target: ExprId,
    pub kind: MutDemandKind,
    pub result_ty: TyId<'db>,
    pub site: SiteId,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(super) enum DeferredTask<'db> {
    Obligation(TraitObligation<'db>),
    Method(PendingMethod<'db>),
    Effects(PendingEffects),
    Negation(PendingNegation),
    TypeEquality(TypeEquality<'db>),
}

#[derive(Debug, Clone)]
pub(super) struct TypeEquality<'db> {
    pub actual: TyId<'db>,
    pub expected: TyId<'db>,
    pub span: DynLazySpan<'db>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TraitObligationOrigin<'db> {
    CallConstraint {
        call_expr: ExprId,
        callable_def: CallableDef<'db>,
        constraint_idx: usize,
    },
    GenericConfirmation,
}

#[derive(Debug, Clone)]
pub(super) struct TraitObligation<'db> {
    pub goal: TraitInstId<'db>,
    pub origin: TraitObligationOrigin<'db>,
    pub span: DynLazySpan<'db>,
}

impl<'db> TyCheckEnv<'db> {}
