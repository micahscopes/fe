//! The compiler's structural implementation of `core::marker::Discard`.
//!
//! A type is `Discard` when values of it may be implicitly dropped at scope
//! exit, overwrite, or unused expression positions (either trivially or by
//! running a `Drop` implementation). Primitives, raw pointers, borrow/view
//! capabilities, function items, empty arrays, and non-`#[linear]` aggregates
//! whose fields are `Discard` (or ADTs with an explicit `Drop` impl) are
//! `Discard`. Manual `impl Discard` items are rejected; the trait solver
//! proves `Discard` goals structurally here.

use common::indexmap::IndexMap;

use super::{
    corelib::resolve_core_trait,
    drop_glue::adt_drop_impl,
    normalize::normalize_ty,
    trait_def::{ImplementorId, ImplementorOrigin, TraitInstId},
    trait_resolution::PredicateListId,
    ty_def::{Kind, PrimTy, ShapeCon, TyBase, TyData, TyId},
};
use crate::analysis::HirAnalysisDb;

/// The structural implementation proving `goal` when it is a `Discard` goal on
/// a type the compiler decomposes, with the component `Discard` subgoals.
pub(crate) fn discard_implementor<'db>(
    db: &'db dyn HirAnalysisDb,
    goal: TraitInstId<'db>,
) -> Option<(ImplementorId<'db>, Vec<TraitInstId<'db>>)> {
    let discard = resolve_core_trait(db, goal.def(db).scope(), &["marker", "Discard"])?;
    if goal.def(db) != discard {
        return None;
    }
    let components = discard_components(db, goal.self_ty(db))?
        .into_iter()
        .map(|component| TraitInstId::new_simple(db, discard, vec![component]))
        .collect();
    let implementor = ImplementorId::new(
        db,
        goal,
        Vec::new(),
        IndexMap::new(),
        ImplementorOrigin::Structural,
    );
    Some((implementor, components))
}

/// The component types through which `ty` is proved `Discard`, or `None` when
/// `ty` is `#[linear]`, unresolved, or not structurally decomposed.
fn discard_components<'db>(db: &'db dyn HirAnalysisDb, ty: TyId<'db>) -> Option<Vec<TyId<'db>>> {
    if ty.is_view(db) || ty.as_capability(db).is_some() {
        return Some(Vec::new());
    }
    let (base, args) = ty.decompose_ty_app(db);
    match base.data(db) {
        TyData::TyBase(TyBase::Prim(PrimTy::Array)) if ty.array_len(db) == Some(0) => {
            Some(Vec::new())
        }
        TyData::TyBase(TyBase::Prim(PrimTy::Tuple(_) | PrimTy::Array)) => Some(
            args.iter()
                .copied()
                .filter(|arg| !matches!(arg.data(db), TyData::ConstTy(_)))
                .collect(),
        ),
        TyData::TyBase(TyBase::Prim(_))
        | TyData::TyBase(TyBase::Func(_) | TyBase::Contract(_) | TyBase::TraitFamily(_))
        | TyData::Never
        | TyData::Invalid(_)
        | TyData::TyVar(_) => Some(Vec::new()),
        TyData::TyBase(TyBase::Shape(ShapeCon::Value)) => Some(
            args.iter()
                .copied()
                .filter(|arg| matches!(arg.kind(db), Kind::Star))
                .collect(),
        ),
        TyData::TyBase(TyBase::Shape(_)) => Some(Vec::new()),
        TyData::TyBase(TyBase::Closure(closure)) => Some(closure.captures(db).to_vec()),
        TyData::TyParam(param)
            if param.is_trait_self()
                && matches!(
                    param.owner,
                    crate::hir_def::scope_graph::ScopeId::Item(crate::hir_def::ItemKind::Trait(
                        trait_,
                    ))
                        if super::trait_resolution::constraint::trait_has_implicit_self_discard(
                            db,
                            trait_,
                            ty,
                        )
                ) =>
        {
            Some(Vec::new())
        }
        TyData::TyParam(_) if !args.is_empty() => Some(
            args.iter()
                .copied()
                .filter(|arg| matches!(arg.kind(db), Kind::Star))
                .collect(),
        ),
        TyData::AssocTy(assoc) => {
            if !assoc_ty_has_implicit_discard(db, *assoc) {
                return None;
            }
            // Only prove `Discard` directly for an unnormalized associated type
            // when it does not normalize further (e.g. an abstract `P::Out` or
            // a stuck/divergent projection), so normalizable projections like
            // `<Src<P> as Make>::Value` resolve uniquely via normalization.
            let norm = normalize_ty(
                db,
                ty,
                assoc.trait_.def(db).scope(),
                PredicateListId::empty_list(db),
            );
            if norm != ty && !norm.has_projection(db) && !norm.has_invalid(db) {
                return None;
            }
            Some(
                args.iter()
                    .copied()
                    .filter(|arg| matches!(arg.kind(db), Kind::Star))
                    .collect(),
            )
        }
        TyData::TyBase(TyBase::Adt(adt)) => {
            if adt.adt_ref(db).is_linear(db) || args.len() != adt.params(db).len() {
                return None;
            }
            if adt_drop_impl(db, adt.adt_ref(db)).is_some() || adt.recursive_cycle(db).is_some() {
                return Some(Vec::new());
            }
            Some(
                adt.fields(db)
                    .iter()
                    .flat_map(|variant| variant.iter_types(db))
                    .map(|field| {
                        normalize_ty(
                            db,
                            field.instantiate(db, args),
                            adt.scope(db),
                            PredicateListId::empty_list(db),
                        )
                    })
                    .collect(),
            )
        }
        _ => None,
    }
}

/// Whether an abstract associated type `assoc` carries an implicit `Discard`
/// bound (i.e. its declaration on the trait does not opt out via `: ?Discard`).
fn assoc_ty_has_implicit_discard<'db>(
    db: &'db dyn HirAnalysisDb,
    assoc: super::ty_def::AssocTy<'db>,
) -> bool {
    let trait_ = assoc.trait_.def(db);
    let scope = trait_.scope();
    let Some(discard_trait) = resolve_core_trait(db, scope, &["marker", "Discard"]) else {
        return false;
    };
    let Some(decl) = trait_.assoc_ty(db, assoc.name) else {
        return false;
    };
    let opted_out = decl.bounds.iter().any(|bound| {
        let crate::hir_def::TypeBound::Relaxed(tr) = bound else {
            return false;
        };
        let Some(path) = tr.path(db).to_opt() else {
            return false;
        };
        matches!(
            crate::analysis::name_resolution::resolve_path(
                db,
                path,
                scope,
                PredicateListId::empty_list(db),
                false,
            ),
            Ok(crate::analysis::name_resolution::PathRes::Trait(t)) if t.def(db) == discard_trait
        )
    });
    !opted_out
}
