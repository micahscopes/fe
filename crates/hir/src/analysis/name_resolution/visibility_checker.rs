use common::ingot::Ingot;
use rustc_hash::FxHashSet;

use crate::core::hir_def::{
    FieldParent, ItemKind, Use,
    scope_graph::{ModuleItemOrigin, ScopeId},
};

use crate::analysis::{
    HirAnalysisDb,
    name_resolution::{
        EarlyNameQueryId, NameDomain, NameResKind, QueryDirective, resolve_imports, resolve_query,
    },
    ty::{
        adt_def::AdtRef,
        const_ty::ConstTyData,
        ty_def::{TyBase, TyData, TyId},
        ty_lower::derive_header_self_ty,
    },
};

pub(super) fn is_authored_module(db: &dyn HirAnalysisDb, scope: ScopeId) -> bool {
    matches!(scope, ScopeId::Item(ItemKind::Mod(_) | ItemKind::TopMod(_)))
        && !scope.is_in_published_item(db)
        && ModuleItemOrigin::for_item(db, scope.item()).is_none()
}

/// Compute the "defining scope" for visibility purposes.
///
/// For a private item, this is the scope within which the item is visible.
/// - For associated functions: the parent of the parent item (i.e. the module containing the impl/trait)
/// - For trait members: always visible (returns `None` to signal "always visible")
/// - For fields/variants: the parent of the containing type
/// - For other items: the direct parent scope
fn def_scope_for_vis<'db>(db: &'db dyn HirAnalysisDb, scope: ScopeId<'db>) -> Option<ScopeId<'db>> {
    match scope {
        ScopeId::Item(ItemKind::Func(func)) => {
            if func.is_associated_func(db) {
                scope
                    .parent_item(db)
                    .and_then(|item| ScopeId::Item(item).parent(db))
            } else {
                scope.parent(db)
            }
        }
        ScopeId::Item(_) => scope.parent(db),
        // Like associated functions: private consts are visible within the
        // module containing the impl, not just inside the impl block.
        ScopeId::ImplConst(..) | ScopeId::Field(..) | ScopeId::Variant(..) => {
            let parent_item = scope.item();
            ScopeId::Item(parent_item).parent(db)
        }
        _ => scope.parent(db),
    }
}

/// Return `true` if the given `scope` is visible from `from_scope`.
pub fn is_scope_visible_from(db: &dyn HirAnalysisDb, scope: ScopeId, from_scope: ScopeId) -> bool {
    is_scope_visible_to(db, scope, from_scope, from_scope.ingot(db), false)
}

/// Check privacy from the destination's ordinary parent chain.
pub(super) fn is_scope_visible_at_destination(
    db: &dyn HirAnalysisDb,
    scope: ScopeId,
    from_scope: ScopeId,
) -> bool {
    is_scope_visible_to(db, scope, from_scope, from_scope.ingot(db), true)
}

/// Return `true` if `scope` is visible to code in the ingot `from_ingot` that
/// runs at `from_scope`. Lexical privacy is judged from `from_scope`; the
/// visibility that names an ingot is judged against `from_ingot`, which is the
/// ingot of `from_scope` unless a body was written by another package than the
/// one it runs in (see `Viewer`).
fn is_scope_visible_to(
    db: &dyn HirAnalysisDb,
    scope: ScopeId,
    from_scope: ScopeId,
    from_ingot: Ingot,
    destination: bool,
) -> bool {
    use crate::core::hir_def::item::Visibility;

    let vis = scope.data(db).vis;

    // Fast path: unrestricted `pub` is visible everywhere.
    if vis.is_pub() {
        return true;
    }

    // Trait members are always visible regardless of their declared visibility.
    if matches!(scope, ScopeId::Item(ItemKind::Func(_)))
        && matches!(scope.parent_item(db), Some(ItemKind::Trait(..)))
    {
        return true;
    }

    let reaches = |def_scope| {
        if !destination {
            return from_scope.is_transitive_child_of(db, def_scope);
        }
        let mut scope = Some(from_scope);
        while let Some(current) = scope {
            if current == def_scope {
                return true;
            }
            scope = current.parent(db);
        }
        false
    };
    match vis {
        Visibility::Public => unreachable!(),

        Visibility::PubIngot => {
            // Visible within the same ingot.
            scope.ingot(db) == from_ingot
        }

        Visibility::PubSuper => {
            // Visible within the grandparent scope (parent of the defining module).
            let Some(def_scope) = def_scope_for_vis(db, scope) else {
                return false;
            };
            match def_scope.parent(db) {
                Some(parent_of_def) => reaches(parent_of_def),
                // At the ingot root, pub(super) behaves like pub(ingot)
                // (matches Rust where pub(super) at crate root = pub(crate)).
                None => scope.ingot(db) == from_ingot,
            }
        }

        Visibility::Private => {
            // Visible within the defining scope only.
            let Some(def_scope) = def_scope_for_vis(db, scope) else {
                return false;
            };
            reaches(def_scope)
        }
    }
}

/// Whether `target` is visible to the package that wrote the template that
/// `scope` is published from. A published body climbs its lexical parents into
/// the provider's quotation, so what the provider's own package may see,
/// beyond what the package that holds `scope` may, is judged against that
/// package. Inherent method selection, which knows the scope but not the
/// expression, admits what any writer of the code could use; the member check
/// of the type checker then decides for the expression's own writer (`Viewer`).
pub(super) fn is_scope_visible_to_lexical_writers(
    db: &dyn HirAnalysisDb,
    target: ScopeId,
    scope: ScopeId,
) -> bool {
    let own = scope.ingot(db);
    let target_ingot = target.ingot(db);
    if own == target_ingot {
        return false;
    }
    let mut current = scope.lex_parent(db);
    while let Some(ancestor) = current {
        if ancestor.ingot(db) == target_ingot {
            return is_scope_visible_to(db, target, scope, target_ingot, false);
        }
        current = ancestor.lex_parent(db);
    }
    false
}

/// Who looks at a name: the place the code runs, the package that wrote it,
/// and the record that its header requests. Name resolution and the member
/// checks of the type checker decide visibility through this one value.
#[derive(Clone, Copy, Debug)]
pub struct Viewer<'db> {
    scope: ScopeId<'db>,
    writer: Ingot<'db>,
    requested: Option<AdtRef<'db>>,
}

impl<'db> Viewer<'db> {
    /// Hand-written code that runs at `scope`: it was written in the package
    /// of `scope`. Code that may have been generated asks `written_in` or
    /// `written_by`.
    pub fn at(db: &'db dyn HirAnalysisDb, scope: ScopeId<'db>) -> Self {
        Self {
            scope,
            writer: scope.ingot(db),
            requested: None,
        }
    }

    /// Code that runs at `scope` and was written where the syntax of `scope`
    /// is: the package of the module that holds the item's text. That is the
    /// package of `scope` for hand-written code and the provider's package for
    /// an item that a provider generated.
    pub fn written_in(db: &'db dyn HirAnalysisDb, scope: ScopeId<'db>) -> Self {
        Self::written_by(db, scope, scope.syntax_top_mod(db).ingot(db))
    }

    /// Code that runs at `scope` and was written by the package `writer`. The
    /// record that the header around it requests is found from `scope`.
    pub fn written_by(db: &'db dyn HirAnalysisDb, scope: ScopeId<'db>, writer: Ingot<'db>) -> Self {
        let requested = if scope.is_in_published_item(db) {
            derive_header_self_ty(db, scope).and_then(|ty| ty.adt_ref(db))
        } else {
            None
        };
        Self {
            scope,
            writer,
            requested,
        }
    }

    /// The same writer and request, looking from `scope`, a place inside the
    /// code that this viewer looks from.
    pub fn moved_to(self, scope: ScopeId<'db>) -> Self {
        Self { scope, ..self }
    }

    /// The place the code runs.
    pub fn scope(self) -> ScopeId<'db> {
        self.scope
    }

    /// Whether the code may use `target`, an item, a field, a variant, or an
    /// inherent method.
    pub fn sees(self, db: &'db dyn HirAnalysisDb, target: ScopeId<'db>) -> bool {
        if self.writer == target.ingot(db) {
            // An item of the writer's package, judged against that package.
            return is_scope_visible_to(db, target, self.scope, self.writer, false);
        }
        if target.syntax_top_mod(db).ingot(db) == self.writer {
            // An item that the writer generated into the package it runs in.
            return is_scope_visible_from(db, target, self.scope);
        }
        if target.data(db).vis.is_pub()
            || matches!(target, ScopeId::Item(ItemKind::Func(_)))
                && matches!(target.parent_item(db), Some(ItemKind::Trait(..)))
        {
            return true;
        }
        let Some(requested) = self.requested else {
            return false;
        };
        match target {
            ScopeId::Field(FieldParent::Struct(struct_), _) => requested == AdtRef::Struct(struct_),
            ScopeId::Field(FieldParent::Variant(variant), _) | ScopeId::Variant(variant) => {
                requested == AdtRef::Enum(variant.enum_)
            }
            _ => false,
        }
    }
}

pub(crate) fn is_ty_visible_from(db: &dyn HirAnalysisDb, ty: TyId, from_scope: ScopeId) -> bool {
    match ty.base_ty(db).data(db) {
        TyData::TyBase(base) => match base {
            TyBase::Prim(_) | TyBase::Closure(_) | TyBase::Shape(_) => true,
            TyBase::Adt(adt) => is_scope_visible_from(db, adt.scope(db), from_scope),
            TyBase::Contract(c) => is_scope_visible_from(db, c.scope(), from_scope),
            TyBase::Func(func) => is_scope_visible_from(db, func.scope(), from_scope),
            TyBase::TypeFn(def) => is_scope_visible_from(db, def.scope(), from_scope),
            TyBase::TraitFamily(family) => {
                is_scope_visible_from(db, family.trait_(db).scope(), from_scope)
            }
        },
        TyData::TyParam(param) => is_scope_visible_from(db, param.scope(db), from_scope),
        // Associated type projections (e.g., `T::Assoc`, `<T as Trait>::Assoc`) are
        // semantic types, not free type items. They should be usable wherever the
        // projection type itself is well-formed, regardless of the visibility of
        // the associated type declaration inside the trait. Treat them as visible.
        TyData::AssocTy(_assoc_ty) => true,

        TyData::ConstTy(const_ty) => match const_ty.data(db) {
            ConstTyData::TyVar(_, _) => true,
            ConstTyData::TyParam(param, _) => {
                is_scope_visible_from(db, param.scope(db), from_scope)
            }
            ConstTyData::Value(_) | ConstTyData::Description(_) | ConstTyData::Invalid(_) => true,
            ConstTyData::Abstract(_, _) | ConstTyData::Computation { .. } => true,
            ConstTyData::UnEvaluated { body, .. } => {
                is_scope_visible_from(db, body.scope(), from_scope)
            }
        },
        // A qualified type `<T as Trait>` names no item: its type and trait
        // are paths of their own, each checked where it is written.
        TyData::TyVar(_) | TyData::Never | TyData::Invalid(_) | TyData::QualifiedTy(_) => true,
        TyData::TyApp(_, _) => unreachable!(),
    }
}

/// Return `true` if `scope` can be named by a plain path written in `from_scope`
/// under Fe's plain-path resolution and segment-visibility rules.
///
/// Each re-export candidate is resolved through [`resolve_query`] in the
/// exporting module so shadowed or ambiguous glob imports are rejected exactly
/// as they are for a written plain path.
pub(super) fn is_scope_nameable_by_plain_path(
    db: &dyn HirAnalysisDb,
    scope: ScopeId,
    from_scope: ScopeId,
) -> bool {
    let mut visiting = FxHashSet::default();
    is_scope_nameable_by_plain_path_impl(db, scope, from_scope, &mut visiting)
}

fn is_scope_nameable_by_plain_path_impl<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    from_scope: ScopeId<'db>,
    visiting: &mut FxHashSet<ScopeId<'db>>,
) -> bool {
    if !is_scope_visible_from(db, scope, from_scope) {
        return false;
    }
    let Some(parent) = scope.parent(db) else {
        return true;
    };
    if !visiting.insert(scope) {
        return false;
    }
    if is_scope_nameable_by_plain_path_impl(db, parent, from_scope, visiting) {
        visiting.remove(&scope);
        return true;
    }

    let target = NameResKind::Scope(scope);
    let directive = QueryDirective::new().disallow_external().disallow_lex();
    let scope_ingot = scope.ingot(db);
    let from_ingot = (from_scope.ingot(db) != scope_ingot).then_some(from_scope.ingot(db));
    let resolves_here = |import_scope: ScopeId<'db>, ident| {
        resolve_query(
            db,
            EarlyNameQueryId::new(db, ident, import_scope, directive),
        )
        .pick(NameDomain::TYPE)
        .as_ref()
        .is_ok_and(|res| res.kind == target && res.is_visible(db, from_scope))
    };

    for ingot in [Some(scope_ingot), from_ingot].into_iter().flatten() {
        let imports = &resolve_imports(db, ingot).1;

        let named_scopes = imports
            .named_resolved
            .iter()
            .filter_map(|(&import_scope, named)| {
                named
                    .iter()
                    .any(|(&ident, bucket)| {
                        bucket.iter_ok().any(|res| res.kind == target)
                            && resolves_here(import_scope, ident)
                    })
                    .then_some(import_scope)
            });
        let glob_scopes = imports
            .glob_resolved
            .iter()
            .filter_map(|(&import_scope, glob)| {
                glob.iter()
                    .any(|(_, map)| {
                        map.iter().any(|(&ident, list)| {
                            list.iter().any(|res| res.kind == target)
                                && resolves_here(import_scope, ident)
                        })
                    })
                    .then_some(import_scope)
            });
        for import_scope in named_scopes.chain(glob_scopes) {
            if is_scope_nameable_by_plain_path_impl(db, import_scope, from_scope, visiting) {
                visiting.remove(&scope);
                return true;
            }
        }
    }

    visiting.remove(&scope);
    false
}

/// Return `true` if the given `use_` is visible from the `ref_scope`.
pub(super) fn is_use_visible(db: &dyn HirAnalysisDb, ref_scope: ScopeId, use_: Use) -> bool {
    let use_scope = ScopeId::from_item(use_.into());
    is_scope_visible_from(db, use_scope, ref_scope)
}
