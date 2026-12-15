use super::{TyChecker, env::Prober};
use crate::{
    analysis::{
        HirAnalysisDb,
        semantic::{EvidenceSink, SemOrigin},
        ty::{
            adt_def::AdtRef,
            const_ty::{ConstCanonEnv, ConstCanonMode, canonicalize_ty_for_mode},
            diagnostics::BodyDiag,
            fold::TyFoldable,
            ty_def::TyId,
            ty_lower::lower_hir_ty,
        },
    },
    hir_def::{EnumVariant, FieldSplice, FieldSpliceSite},
};

#[derive(Clone, Copy, Debug)]
pub(super) struct FieldOwner<'db> {
    pub ty: TyId<'db>,
    pub variant: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct FieldOwnerComparison<'db> {
    reflected: FieldOwner<'db>,
    applied: FieldOwner<'db>,
    site: FieldSpliceSite,
    context: ConstCanonEnv<'db>,
    /// The code that the comparison belongs to, where the evidence of
    /// computing the owners is recorded.
    origin: SemOrigin<'db>,
}

impl<'db> TyChecker<'db> {
    /// Check the reflected component against the owner and ordinal selected
    /// by ordinary place, record, or binding resolution.
    pub(super) fn check_field_splice(
        &mut self,
        splice: FieldSplice<'db>,
        applied: FieldOwner<'db>,
        index: Option<usize>,
        origin: SemOrigin<'db>,
    ) -> bool {
        let reflected = FieldOwner {
            ty: lower_hir_ty(
                self.db,
                splice.owner,
                self.env.scope(),
                self.env.assumptions(),
            ),
            variant: splice.variant,
        };
        let comparison = FieldOwnerComparison {
            reflected,
            applied,
            site: splice.site,
            context: ConstCanonEnv::new(self.env.scope(), self.env.assumptions(), None),
            origin,
        };
        self.compare_field_owners(comparison, index == Some(splice.index))
            .unwrap_or(true)
    }

    /// Deferred owner equality follows body inference, including any
    /// constraints placed on the actual owner by the rest of the body.
    pub(super) fn resolve_field_owner(&mut self, comparison: FieldOwnerComparison<'db>) -> bool {
        self.compare_field_owners(comparison, true).is_some()
    }

    fn compare_field_owners(
        &mut self,
        mut comparison: FieldOwnerComparison<'db>,
        same_index: bool,
    ) -> Option<bool> {
        let db = self.db;
        for owner in [&mut comparison.reflected, &mut comparison.applied] {
            if self.final_pass {
                owner.ty = owner
                    .ty
                    .fold_with(db, &mut Prober::new(&mut self.table, self.env.scope()));
            }
            owner.ty =
                self.canonical_field_owner_ty(owner.ty, comparison.context, comparison.origin);
        }
        let FieldOwnerComparison {
            reflected,
            applied,
            site,
            context,
            origin,
        } = comparison;
        let reflected_base = reflected.ty.base_ty(db);
        let applied_base = applied.ty.base_ty(db);
        if reflected_base.has_invalid(db) || applied_base.has_invalid(db) {
            return Some(false);
        }
        if reflected_base == applied_base && reflected.variant == applied.variant && same_index {
            if reflected.ty.has_invalid(db) || applied.ty.has_invalid(db) {
                return Some(false);
            }
            if reflected.ty == applied.ty {
                return Some(true);
            }

            if reflected.ty.has_var(db) || applied.ty.has_var(db) {
                // Ordinary uses of the receiver or record settle its arguments
                // first. A splice can complete an open equality only after that.
                if !self.final_pass {
                    self.env.register_field_owner(comparison);
                    return None;
                }

                let snapshot = self.table.snapshot();
                if self.table.unify(reflected.ty, applied.ty).is_ok()
                    && self.canonical_field_owner_ty(reflected.ty, context, origin)
                        == self.canonical_field_owner_ty(applied.ty, context, origin)
                {
                    self.table.commit(snapshot);
                    return Some(true);
                }
                self.table.rollback_to(snapshot);
            }
        }

        self.push_diag(BodyDiag::ReflectedFieldSplice {
            site,
            reason: format!(
                "this field belongs to `{}`, but the use selects a component of `{}`",
                reflected.display(db),
                applied.display(db),
            ),
        });
        Some(false)
    }

    fn canonical_field_owner_ty(
        &mut self,
        ty: TyId<'db>,
        context: ConstCanonEnv<'db>,
        origin: SemOrigin<'db>,
    ) -> TyId<'db> {
        let folded = ty.fold_with(self.db, &mut self.table);
        // Canonicalizing can evaluate constants, and whether the splice is
        // accepted depends on the result, so the typed body of the code that
        // holds the splice carries the evidence and its access walk judges it.
        let mut sink = EvidenceSink::for_query();
        let canonical = canonicalize_ty_for_mode(
            self.db,
            folded,
            context,
            ConstCanonMode::Identity,
            &mut sink,
        );
        self.env.record_ctfe_evidence(origin, sink.finish(self.db));
        canonical
    }
}

impl<'db> FieldOwner<'db> {
    fn display(self, db: &'db dyn HirAnalysisDb) -> String {
        let ty = self.ty.pretty_print(db);
        if let Some(index) = self.variant
            && let Some(AdtRef::Enum(decl)) = self.ty.adt_ref(db)
            && let Some(name) = EnumVariant::new(decl, index).name(db)
        {
            format!("{ty}::{name}")
        } else {
            ty.clone()
        }
    }
}
