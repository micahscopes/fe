use crate::analysis::HirAnalysisDb;
use crate::analysis::semantic::{SemanticInstanceKey, instance::row_expansion_for_key};
use crate::analysis::ty::corelib::resolve_lib_trait_path;
use crate::analysis::ty::diagnostics::{BodyDiag, FuncBodyDiag};
use crate::analysis::ty::effects::{EffectKeyKind, rows::RowExpansion};
use crate::analysis::ty::trait_def::ImplementorOrigin;
use crate::analysis::ty::trait_resolution::TraitSolveCx;
use crate::analysis::ty::ty_check::{BodyOwner, Callable, EffectParamSite, TypedBody};
use crate::analysis::ty::ty_def::{BorrowKind, ClosureDef, InvalidCause, TyId};
use crate::hir_def::{
    Body, CallableDef, Cond, CondId, Expr, ExprId, Func, Partial, Pat, Stmt, StmtId,
};
use crate::semantic::{EffectEnvView, EffectRequirement, EffectRequirementKey};
use crate::span::DynLazySpan;

fn immutable_trait_provider(requirement: &EffectRequirement<'_>) -> bool {
    !requirement.is_mut && matches!(requirement.key, EffectRequirementKey::Trait(_))
}

fn const_declaration_requirement(requirement: &EffectRequirement<'_>) -> bool {
    !requirement.is_mut
        && matches!(
            requirement.key,
            EffectRequirementKey::Trait(_) | EffectRequirementKey::Row(_)
        )
}

/// A declaration may use immutable trait providers and rows that each
/// instance expands.
fn const_fn_requirements<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
    mode: Option<BorrowKind>,
) -> Option<Vec<EffectRequirement<'db>>> {
    if !func.has_effects(db) {
        return Some(Vec::new());
    }
    if func.is_extern(db) {
        return None;
    }
    let requirements = EffectEnvView::new(EffectParamSite::Func(func, mode)).requirements(db);
    (requirements.len() == func.effects(db).data(db).len()
        && requirements.iter().all(const_declaration_requirement))
    .then_some(requirements)
}

/// What an instance of a `const fn` needs from its caller, once its rows are
/// expanded for that instance.
pub(crate) enum InstanceEffects<'db> {
    Pure,
    ImmutableProviders,
    Unsupported,
    Blocked(TyId<'db>),
}

/// Classify an instance's effects using the same row expansion as call
/// lowering. A row introduces no slot of its own: each component of its
/// expansion must be an immutable trait provider.
pub(crate) fn const_instance_effects<'db>(
    db: &'db dyn HirAnalysisDb,
    key: SemanticInstanceKey<'db>,
) -> InstanceEffects<'db> {
    let requirements = match key.owner(db) {
        BodyOwner::Func(func, mode) => const_fn_requirements(db, func, mode),
        BodyOwner::Closure { def, .. } => {
            let requirements = EffectEnvView::new(EffectParamSite::Closure(def)).requirements(db);
            requirements
                .iter()
                .all(const_declaration_requirement)
                .then_some(requirements)
        }
        _ => None,
    };
    let Some(requirements) = requirements else {
        return InstanceEffects::Unsupported;
    };
    let has_providers = requirements.iter().any(immutable_trait_provider);
    if requirements
        .iter()
        .any(|requirement| requirement.key.key_row().is_some())
    {
        return classify_expanded_effects(db, &row_expansion_for_key(db, key), has_providers);
    }
    provider_effects(has_providers)
}

fn classify_expanded_effects<'db>(
    db: &'db dyn HirAnalysisDb,
    expansion: &RowExpansion<'db>,
    mut has_providers: bool,
) -> InstanceEffects<'db> {
    if expansion.instantiation_failed {
        return InstanceEffects::Unsupported;
    }
    let mut dependency = None;
    for row in expansion.abstract_rows.iter().map(|&(_, row)| row).chain(
        expansion
            .components
            .iter()
            .filter_map(|component| component.requirement.key.key_row()),
    ) {
        let Some(ty) = row
            .inst
            .args(db)
            .iter()
            .copied()
            .chain(row.inst.assoc_type_bindings(db).values().copied())
            .find(|ty| ty.has_param(db) || ty.has_var(db) || ty.has_projection(db))
        else {
            return InstanceEffects::Unsupported;
        };
        dependency.get_or_insert(ty);
    }
    for component in &expansion.components {
        let requirement = &component.requirement;
        if immutable_trait_provider(requirement) {
            has_providers = true;
        } else if requirement.is_mut || requirement.key.key_row().is_none() {
            return InstanceEffects::Unsupported;
        }
    }
    if let Some(dependency) = dependency {
        return InstanceEffects::Blocked(dependency);
    }
    provider_effects(has_providers)
}

fn provider_effects<'db>(has_providers: bool) -> InstanceEffects<'db> {
    if has_providers {
        InstanceEffects::ImmutableProviders
    } else {
        InstanceEffects::Pure
    }
}

/// The `const fn` that a closure written in compile-time code belongs to. The
/// closure is compile-time code, held to the const rules of that function. A
/// closure of any other owner is not: it is run-time code. A closure nested in
/// a closure belongs to the nearest owner that is not a closure.
pub(crate) fn const_closure_parent<'db>(
    db: &'db dyn HirAnalysisDb,
    def: ClosureDef<'db>,
) -> Option<Func<'db>> {
    match BodyOwner::closure_parent(db, def) {
        Some(BodyOwner::Func(func, _)) if func.is_const(db) => Some(func),
        _ => None,
    }
}

/// The method to name when a call of `func` is refused as not a `const fn`:
/// the one a trait call runs, so that the refusal says which implementation
/// was selected. A call of any other function names no second place.
pub(crate) fn non_const_implementation<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
) -> Option<Func<'db>> {
    (func.containing_impl_trait(db).is_some() || func.containing_trait(db).is_some())
        .then_some(func)
}

pub(crate) fn check_const_fn_body<'db>(
    db: &'db dyn HirAnalysisDb,
    func: Func<'db>,
    mode: Option<BorrowKind>,
    typed_body: &TypedBody<'db>,
) -> Vec<FuncBodyDiag<'db>> {
    let Some(body) = func.body(db) else {
        return Vec::new();
    };

    let mut diags = ConstFnChecker::run(db, body, typed_body, true).diags;
    if const_fn_requirements(db, func, mode).is_none() {
        diags.insert(
            0,
            BodyDiag::ConstFnEffectsNotAllowed(func.span().effects().into()).into(),
        );
    }
    diags
}

/// Shared const-language checks for function bodies and declaration predicates.
pub(crate) fn check_const_body_expressions<'db>(
    db: &'db dyn HirAnalysisDb,
    body: Body<'db>,
    typed_body: &TypedBody<'db>,
) -> Vec<FuncBodyDiag<'db>> {
    ConstFnChecker::run(db, body, typed_body, false).diags
}

/// The first call that a constant may not make, as the failure evaluation
/// reports at that call. A generic constant waits on its parameters before
/// reaching such a call, so constants are held to the const language before
/// they are evaluated, as `const fn` bodies are.
pub(crate) fn const_body_language_failure<'db>(
    db: &'db dyn HirAnalysisDb,
    body: Body<'db>,
    typed_body: &TypedBody<'db>,
) -> Option<InvalidCause<'db>> {
    ConstFnChecker::run(db, body, typed_body, false).failure
}

struct ConstFnChecker<'db, 'a> {
    db: &'db dyn HirAnalysisDb,
    body: Body<'db>,
    typed_body: &'a TypedBody<'db>,
    /// Whether closures are checked as part of the body: they are in a
    /// `const fn`, and refused in a constant initializer or an array length.
    closures: bool,
    diags: Vec<FuncBodyDiag<'db>>,
    failure: Option<InvalidCause<'db>>,
}

impl<'db, 'a> ConstFnChecker<'db, 'a> {
    fn run(
        db: &'db dyn HirAnalysisDb,
        body: Body<'db>,
        typed_body: &'a TypedBody<'db>,
        closures: bool,
    ) -> Self {
        let mut checker = Self {
            db,
            body,
            typed_body,
            closures,
            diags: Vec::new(),
            failure: None,
        };
        checker.check_expr(body.expr(db));
        checker
    }

    fn push(&mut self, diag: BodyDiag<'db>, failure: InvalidCause<'db>) {
        self.diags.push(diag.into());
        self.failure.get_or_insert(failure);
    }

    /// Reports a callee that a `const fn` cannot call at `site`, and returns
    /// whether it reported one.
    fn check_callable(
        &mut self,
        primary: DynLazySpan<'db>,
        site: ExprId,
        callable: &Callable<'db>,
    ) -> bool {
        // A call through a bound or a provider is decided at each compile-time
        // use that reaches it, against the implementation that use selects;
        // here only a call whose implementation is decided is judged.
        let Some(callee) = self.decided_callable_func(callable) else {
            return false;
        };

        let (body, expr) = (self.body, site);
        let (diag, failure) = if !callee.is_const(self.db) {
            (
                BodyDiag::ConstFnNonConstCall {
                    primary,
                    callee: callable.callable_def(),
                },
                InvalidCause::ConstEvalNonConstCall {
                    body,
                    expr,
                    implementation: non_const_implementation(self.db, callee),
                },
            )
        } else if const_fn_requirements(self.db, callee, callable.mode()).is_none() {
            (
                BodyDiag::ConstFnEffectfulCall {
                    primary,
                    callee: callable.callable_def(),
                },
                InvalidCause::ConstEvalUnsupported { body, expr },
            )
        } else {
            return false;
        };
        self.push(diag, failure);
        true
    }

    /// The function the call runs, when the checker can decide it from the
    /// call's recorded evidence: the implementation a trait call selects, or
    /// the callee itself when the call is of no trait method. A trait call
    /// whose implementation depends on the instance is not decided here.
    fn decided_callable_func(&self, callable: &Callable<'db>) -> Option<Func<'db>> {
        let CallableDef::Func(func) = callable.callable_def() else {
            return None;
        };
        match callable.selected_method(
            self.db,
            TraitSolveCx::new(self.db, self.body.scope())
                .with_assumptions(self.typed_body.assumptions()),
        ) {
            // A generated header still uses the trait declaration until its
            // members have been prepared.
            Some(method) if method.declared_only_impl().is_some() => Some(func),
            Some(method) if matches!(method.origin(self.db), ImplementorOrigin::Assumption) => self
                .undecided_callable(func, callable)
                .map(|nominal| method.body().unwrap_or(nominal)),
            Some(method) => method
                .body()
                .or_else(|| self.undecided_callable(func, callable)),
            _ => self.undecided_callable(func, callable),
        }
    }

    fn undecided_callable(&self, func: Func<'db>, callable: &Callable<'db>) -> Option<Func<'db>> {
        // Only the canonical callable traits resolve constness at the use.
        let defers = callable.trait_inst().is_some_and(|inst| {
            ["core::functional::Fn", "core::functional::FnMut"]
                .into_iter()
                .any(|path| {
                    resolve_lib_trait_path(self.db, func.scope(), path) == Some(inst.def(self.db))
                })
        });
        (!defers).then_some(func)
    }

    fn check_call_target(&mut self, expr: ExprId) {
        let Some(callable) = self.typed_body.callable_expr(expr) else {
            return;
        };
        // One diagnostic per call: the providers a call passes are checked
        // only when the callee itself may be called.
        if self.check_callable(expr.span(self.body).into(), expr, callable) {
            return;
        }
        if self.typed_body.call_effect_args(expr).is_some_and(|args| {
            args.iter().any(|arg| {
                arg.required_mut
                    || !matches!(arg.key_kind, EffectKeyKind::Trait | EffectKeyKind::Row)
                    || arg.provider.is_some_and(|space| {
                        space != crate::analysis::ty::provider::AddressSpace::Memory
                    })
                    || arg.provider_target_ty.is_some()
            })
        }) {
            self.push(
                BodyDiag::ConstFnEffectfulCall {
                    primary: expr.span(self.body).into(),
                    callee: callable.callable_def(),
                },
                InvalidCause::ConstEvalUnsupported {
                    body: self.body,
                    expr,
                },
            );
        }
    }

    fn check_stmt(&mut self, stmt: StmtId) {
        let Partial::Present(stmt_data) = stmt.data(self.db, self.body) else {
            return;
        };

        match stmt_data {
            Stmt::Let(pat, _ty, init, else_) => {
                self.check_let_pat(*pat);
                for expr in init.iter().chain(else_) {
                    self.check_expr(*expr);
                }
            }
            Stmt::For(pat, iter, body, _) => {
                self.check_let_pat(*pat);
                self.check_expr(*iter);
                if let Some(plan) = self.typed_body.for_loop_plan(stmt) {
                    let span: DynLazySpan<'db> = stmt.span(self.body).into();
                    for call in &plan.calls {
                        self.check_callable(span.clone(), *iter, &call.callable);
                    }
                }
                self.check_expr(*body);
            }
            Stmt::While(cond, body) => {
                self.check_cond(*cond);
                self.check_expr(*body);
            }
            Stmt::Continue | Stmt::Break => {}
            Stmt::Return(expr) => {
                if let Some(expr) = expr {
                    self.check_expr(*expr);
                }
            }
            Stmt::Yield(expr) | Stmt::Expr(expr) | Stmt::Loop(expr) => self.check_expr(*expr),
        }
    }

    fn check_let_pat(&mut self, pat: crate::hir_def::PatId) {
        let Partial::Present(pat_data) = pat.data(self.db, self.body) else {
            return;
        };

        match pat_data {
            Pat::WildCard | Pat::Rest => {}
            Pat::Lit(_) | Pat::Path(_, _) => {}
            Pat::Tuple(elems) | Pat::PathTuple(_, elems) => {
                elems.iter().for_each(|elem| self.check_let_pat(*elem));
            }
            Pat::Record(_, fields) => fields
                .iter()
                .for_each(|field| self.check_let_pat(field.pat)),
            Pat::Or(lhs, rhs) => {
                self.check_let_pat(*lhs);
                self.check_let_pat(*rhs);
            }
        }
    }

    fn check_expr(&mut self, expr: ExprId) {
        let Partial::Present(expr_data) = expr.data(self.db, self.body) else {
            return;
        };

        match expr_data {
            Expr::Lit(
                crate::hir_def::LitKind::Int(_)
                | crate::hir_def::LitKind::Bool(_)
                | crate::hir_def::LitKind::String(_)
                | crate::hir_def::LitKind::Byte(_),
            )
            | Expr::Path(_) => {}

            Expr::Block(stmts, _) => stmts.iter().for_each(|stmt| self.check_stmt(*stmt)),

            Expr::Closure { body, .. } if self.closures => self.check_expr(*body),
            Expr::Closure { .. } => self.push(
                BodyDiag::ClosureInConstContext {
                    primary: expr.span(self.body).into(),
                },
                InvalidCause::ConstEvalUnsupported {
                    body: self.body,
                    expr,
                },
            ),

            Expr::Bin(lhs, rhs, _) => {
                self.check_expr(*lhs);
                self.check_expr(*rhs);
                self.check_call_target(expr);
            }

            Expr::Un(inner, _) => {
                self.check_expr(*inner);
                self.check_call_target(expr);
            }

            Expr::Field(inner, _)
            | Expr::ArrayRep(inner, _)
            | Expr::Cast(inner, _)
            | Expr::Try(inner) => {
                self.check_expr(*inner);
            }

            Expr::If(cond, then, else_) => {
                self.check_cond(*cond);
                self.check_expr(*then);
                if let Some(else_) = else_ {
                    self.check_expr(*else_);
                }
            }
            Expr::Call(_, args) => {
                // A callable value's call runs a method on the callee.
                if let Some(callee) = self.typed_body.call_receiver(self.db, expr) {
                    self.check_expr(callee);
                }
                args.iter().for_each(|arg| self.check_expr(arg.expr));
                self.check_call_target(expr);
            }
            Expr::ItemQuote(holes, _) => holes.iter().for_each(|&hole| self.check_expr(hole)),
            Expr::UnsupportedMacroCall => {}
            Expr::Assert(args) => args.iter().for_each(|arg| self.check_expr(arg.expr)),
            Expr::MethodCall(receiver, _name, _generic_args, args) => {
                self.check_expr(*receiver);
                args.iter().for_each(|arg| self.check_expr(arg.expr));
                self.check_call_target(expr);
            }
            Expr::Match(scrutinee, arms) => {
                self.check_expr(*scrutinee);
                if let Some(arms) = arms.clone().to_opt() {
                    arms.iter().for_each(|arm| {
                        self.check_match_pat(arm.pat);
                        self.check_expr(arm.body);
                    });
                }
            }
            Expr::Assign(lhs, rhs) | Expr::AugAssign(lhs, rhs, _) => {
                self.check_expr(*lhs);
                self.check_expr(*rhs);
                self.check_call_target(expr);
            }
            Expr::With(bindings, body) => {
                for binding in bindings {
                    self.check_expr(binding.value);
                }
                self.check_expr(*body);
            }
            Expr::RecordInit(_path, fields) => {
                fields.iter().for_each(|field| self.check_expr(field.expr));
            }

            Expr::Tuple(elems) | Expr::Array(elems) => {
                elems.iter().for_each(|elem| self.check_expr(*elem));
            }
        }
    }

    fn check_cond(&mut self, cond: CondId) {
        let Partial::Present(cond_data) = cond.data(self.db, self.body) else {
            return;
        };

        match cond_data {
            Cond::Expr(expr) => self.check_expr(*expr),
            Cond::Let(pat, value) => {
                self.check_let_pat(*pat);
                self.check_expr(*value);
            }
            Cond::Bin(lhs, rhs, _) => {
                self.check_cond(*lhs);
                self.check_cond(*rhs);
            }
        }
    }

    fn check_match_pat(&mut self, pat: crate::hir_def::PatId) {
        let Partial::Present(pat_data) = pat.data(self.db, self.body) else {
            return;
        };

        match pat_data {
            Pat::WildCard | Pat::Rest => {}
            Pat::Lit(_) | Pat::Path(_, _) => {}
            Pat::Tuple(elems) | Pat::PathTuple(_, elems) => {
                elems.iter().for_each(|elem| self.check_match_pat(*elem));
            }
            Pat::Record(_, fields) => fields
                .iter()
                .for_each(|field| self.check_match_pat(field.pat)),
            Pat::Or(lhs, rhs) => {
                self.check_match_pat(*lhs);
                self.check_match_pat(*rhs);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        analysis::ty::effects::rows::{RowComponentRequirement, RowPath},
        test_db::{HirAnalysisTestDb, find_func},
    };

    #[test]
    fn const_effects_distinguish_empty_failed_and_dependent_nested_rows() {
        let mut db = HirAnalysisTestDb::default();
        let file = db.new_stand_alone(
            "const_rows.fe".into(),
            "const fn consume<F: Fn(u256) -> u256>() uses F::E {}",
        );
        let (module, _) = db.top_mod(file);
        let func = find_func(&db, module, "consume");
        let mut requirement = const_fn_requirements(&db, func, None)
            .unwrap()
            .pop()
            .unwrap();
        let row = requirement.key.key_row().unwrap();
        let mut expansion = RowExpansion::default();
        assert!(matches!(
            classify_expanded_effects(&db, &expansion, false),
            InstanceEffects::Pure
        ));
        expansion.instantiation_failed = true;
        assert!(matches!(
            classify_expanded_effects(&db, &expansion, false),
            InstanceEffects::Unsupported
        ));
        expansion.instantiation_failed = false;
        expansion.abstract_rows.push((requirement.binding_idx, row));
        let InstanceEffects::Blocked(direct) = classify_expanded_effects(&db, &expansion, false)
        else {
            panic!("expected the direct row to block on the generic parameter");
        };
        expansion.abstract_rows.clear();
        let path = RowPath::entry(requirement.binding_idx);
        expansion.components.push(RowComponentRequirement {
            path: path.clone(),
            requirement: requirement.clone(),
        });
        assert!(
            matches!(classify_expanded_effects(&db, &expansion, false), InstanceEffects::Blocked(nested) if direct == nested)
        );
        let mut immutable = requirement.clone();
        immutable.key = EffectRequirementKey::Trait(row.inst);
        expansion.components[0].requirement = immutable;
        assert!(matches!(
            classify_expanded_effects(&db, &expansion, false),
            InstanceEffects::ImmutableProviders
        ));
        expansion.components[0].requirement.key = EffectRequirementKey::Type(TyId::u256(&db));
        assert!(matches!(
            classify_expanded_effects(&db, &expansion, false),
            InstanceEffects::Unsupported
        ));
        expansion.components[0].requirement = requirement.clone();
        requirement.is_mut = true;
        expansion
            .components
            .push(RowComponentRequirement { path, requirement });
        assert!(matches!(
            classify_expanded_effects(&db, &expansion, false),
            InstanceEffects::Unsupported
        ));
    }
}
