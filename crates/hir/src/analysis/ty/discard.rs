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
        | TyData::Never => Some(Vec::new()),
        TyData::TyBase(TyBase::Shape(ShapeCon::Value)) => Some(
            args.iter()
                .copied()
                .filter(|arg| matches!(arg.kind(db), Kind::Star))
                .collect(),
        ),
        TyData::TyBase(TyBase::Shape(_)) => Some(Vec::new()),
        TyData::TyBase(TyBase::Closure(closure)) => Some(closure.captures(db).to_vec()),
        TyData::TyParam(_) | TyData::AssocTy(_) if !args.is_empty() => Some(
            args.iter()
                .copied()
                .filter(|arg| matches!(arg.kind(db), Kind::Star))
                .collect(),
        ),
        TyData::TyBase(TyBase::Adt(adt)) => {
            if adt.adt_ref(db).is_linear(db) || args.len() != adt.params(db).len() {
                return None;
            }
            if adt_drop_impl(db, adt.adt_ref(db)).is_some() {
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
