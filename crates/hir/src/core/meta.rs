//! Compiler-issued compile-time reflection handles and identifier spellings.
//!
//! No user constructor issues these values. All reflection queries share one
//! structural authority check against the requesting scope, preserving authored
//! provenance for private and dependency definitions without exposing
//! implementation sets or layout internals.

use common::generation::{RequestSite, ScopedBindingKind};
use common::persistent_list::{PersistentList, StepMeter};
use num_bigint::Sign;
use parser::ast::{self, prelude::*};
use salsa::SalsaValue;

use crate::{
    analysis::{
        HirAnalysisDb,
        name_resolution::{PendingModule, is_scope_visible_from},
        semantic::{EvidenceSink, SemConstId, SemConstScalar, SemConstValue},
        ty::{
            adt_def::{AdtRef, instantiate_adt_field_shape},
            const_ty::ConstTyData,
            corelib::resolve_lib_type_path,
            fold::TyFoldable,
            ty_def::{PrimTy, ShapeCon, TyBase, TyData, TyId, TyParam},
            visitor::{TyVisitable, TyVisitor},
        },
    },
    hir_def::{
        Enum, EnumVariant, FieldParent, GenericParamOwner, IdentId, ItemKind, StringId, Struct,
        VariantKind,
        scope_graph::{ModuleItemOrigin, ScopeId},
    },
    span::{DynLazySpan, HirOrigin},
};

const META_CARRIER_PATHS: &[&str] = &[
    "core::meta::Type",
    "core::meta::Field",
    "core::meta::Variant",
    "core::meta::Ident",
    "core::meta::Code",
];

/// Pack a compiler-issued `TypeHandle` as the canonical `core::meta::Type`
/// constant argument for provider CTFE evaluation.
pub fn type_handle_argument<'db>(
    db: &'db dyn HirAnalysisDb,
    handle: TypeHandle<'db>,
) -> Option<SemConstId<'db>> {
    let carrier = resolve_lib_type_path(db, handle.requesting_scope(), "core::meta::Type")?;
    Some(SemConstId::new(
        db,
        SemConstValue::Meta {
            ty: carrier,
            value: MetaValue::Type(handle),
        },
    ))
}

/// First compile-time-only carrier type (`core::meta::{Type, Field, Variant, Ident, Code<K>}`)
/// reached inside `ty`, if any.
pub fn ty_contains_meta_carrier<'db>(
    db: &'db dyn HirAnalysisDb,
    ty: TyId<'db>,
) -> Option<TyId<'db>> {
    fn visit<'db>(
        db: &'db dyn HirAnalysisDb,
        ty: TyId<'db>,
        seen_adts: &mut rustc_hash::FxHashSet<crate::analysis::ty::adt_def::AdtDef<'db>>,
    ) -> Option<TyId<'db>> {
        let ty = ty.as_view(db).unwrap_or(ty);
        if is_canonical_meta_carrier_ty(db, ty) {
            return Some(ty);
        }
        let (base, args) = ty.decompose_ty_app(db);
        if let TyData::TyBase(TyBase::Adt(adt)) = base.data(db)
            && seen_adts.insert(*adt)
        {
            for (variant, fields) in adt.fields(db).iter().enumerate() {
                for field in 0..fields.num_types() {
                    let field_ty = instantiate_adt_field_shape(db, *adt, variant, field, args);
                    if let Some(meta) = visit(db, field_ty, seen_adts) {
                        return Some(meta);
                    }
                }
            }
        }
        for &arg in args {
            if let Some(meta) = visit(db, arg, seen_adts) {
                return Some(meta);
            }
        }
        if let TyData::AssocTy(assoc) = ty.data(db) {
            for &arg in assoc.trait_.args(db) {
                if let Some(meta) = visit(db, arg, seen_adts) {
                    return Some(meta);
                }
            }
        }
        None
    }

    visit(db, ty, &mut rustc_hash::FxHashSet::default())
}

/// Whether `ty` is one of the canonical compile-time carrier types in `core::meta`.
pub fn is_canonical_meta_carrier_ty<'db>(db: &'db dyn HirAnalysisDb, ty: TyId<'db>) -> bool {
    let ty = ty.as_view(db).unwrap_or(ty);
    let (base, _) = ty.decompose_ty_app(db);
    let TyData::TyBase(TyBase::Adt(adt)) = base.data(db) else {
        return false;
    };
    let scope = adt.scope(db);
    META_CARRIER_PATHS
        .iter()
        .any(|path| resolve_lib_type_path(db, scope, path) == Some(base))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, SalsaValue)]
pub enum DeclaredOwner<'db> {
    Struct(Struct<'db>),
    Enum(Enum<'db>),
}

impl<'db> DeclaredOwner<'db> {
    pub fn scope(self) -> ScopeId<'db> {
        match self {
            Self::Struct(s) => s.scope(),
            Self::Enum(e) => e.scope(),
        }
    }

    pub fn adt_ref(self) -> AdtRef<'db> {
        match self {
            Self::Struct(s) => AdtRef::Struct(s),
            Self::Enum(e) => AdtRef::Enum(e),
        }
    }
}

/// Authored field provenance carried on `TypeHandle` when obtained from
/// `field_type(f)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, SalsaValue)]
pub struct FieldProvenance<'db> {
    pub owner_ty: TyId<'db>,
    pub declared: Option<DeclaredOwner<'db>>,
    pub variant_index: Option<usize>,
    pub field_index: usize,
}

/// How a compiler-issued `TypeHandle` was obtained.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, SalsaValue)]
pub enum TypeOrigin<'db> {
    /// Subject type passed into a derive provider.
    Subject,
    /// Type obtained via `core::meta::type_of<T>()`.
    TypeOf { scope: ScopeId<'db> },
    /// Field type obtained via `core::meta::field_type(f)`.
    FieldOf(FieldProvenance<'db>),
}

/// Single compiler-issued handle backing `core::meta::Type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, SalsaValue)]
pub struct TypeHandle<'db> {
    ty: TyId<'db>,
    requesting_scope: ScopeId<'db>,
    origin: TypeOrigin<'db>,
}

/// Distinct enum variant identity backing `core::meta::Variant`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, SalsaValue)]
pub struct VariantHandle<'db> {
    owner: TypeHandle<'db>,
    enum_: Enum<'db>,
    index: usize,
}

/// Owner of a reflected field identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, SalsaValue)]
pub enum FieldOwner<'db> {
    Struct {
        owner: TypeHandle<'db>,
        struct_: Struct<'db>,
    },
    Tuple {
        owner: TypeHandle<'db>,
        arity: usize,
    },
    Variant(VariantHandle<'db>),
}

/// Distinct field identity backing `core::meta::Field`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, SalsaValue)]
pub struct FieldHandle<'db> {
    owner: FieldOwner<'db>,
    index: usize,
}

/// A compiler-issued identifier spelling. Interning retains provenance per
/// occurrence, while semantic equality compares the spelling.
#[salsa::interned]
#[derive(Debug)]
pub struct IdentHandle<'db> {
    spelling: IdentId<'db>,
    scope: ScopeId<'db>,
    operation: Option<(common::file::File, parser::TextRange)>,
    interval: Option<(usize, usize)>,
}

impl<'db> IdentHandle<'db> {
    pub(crate) fn issue(
        db: &'db dyn HirAnalysisDb,
        spelling: &str,
        scope: ScopeId<'db>,
        operation: Option<(common::file::File, parser::TextRange)>,
        interval: Option<(usize, usize)>,
    ) -> Result<Self, &'static str> {
        if !parser::lexer::is_identifier(spelling) {
            return Err("expected one Fe identifier");
        }
        Ok(Self::new(
            db,
            IdentId::new(db, spelling.to_owned()),
            scope,
            operation,
            interval,
        ))
    }

    pub fn text(self, db: &'db dyn HirAnalysisDb) -> &'db str {
        self.spelling(db).data(db)
    }

    fn validate(self, db: &'db dyn HirAnalysisDb) -> Result<(), &'static str> {
        if !parser::lexer::is_identifier(self.text(db)) {
            return Err("expected one Fe identifier");
        }
        if self
            .interval(db)
            .is_some_and(|(start, end)| end.checked_sub(start) != Some(self.text(db).len()))
        {
            return Err("identifier span does not match its spelling");
        }
        Ok(())
    }

    pub fn freeze(self, db: &'db dyn HirAnalysisDb) -> common::generation::FrozenIdent {
        common::generation::FrozenIdent {
            spelling: self.text(db).to_owned(),
            operation: self.operation(db).and_then(|(file, range)| {
                Some(common::generation::FrozenDeclRef::Authored {
                    file: file.url(db)?,
                    range,
                })
            }),
            interval: *self.interval(db),
        }
    }
}

/// Compiler-issued metadata payload carried in `SemConstValue::Meta`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, SalsaValue)]
pub enum MetaValue<'db> {
    Type(TypeHandle<'db>),
    Variant(VariantHandle<'db>),
    Field(FieldHandle<'db>),
    Ident(IdentHandle<'db>),
}

impl<'db> MetaValue<'db> {
    pub(crate) fn scope(self, db: &'db dyn HirAnalysisDb) -> ScopeId<'db> {
        match self {
            Self::Type(ty) => ty.requesting_scope(),
            Self::Variant(variant) => variant.owner().requesting_scope(),
            Self::Field(field) => field.owner_type().requesting_scope(),
            Self::Ident(ident) => *ident.scope(db),
        }
    }

    pub(crate) fn carrier_path(self) -> &'static str {
        match self {
            Self::Type(_) => "core::meta::Type",
            Self::Variant(_) => "core::meta::Variant",
            Self::Field(_) => "core::meta::Field",
            Self::Ident(_) => "core::meta::Ident",
        }
    }

    pub fn validate(self, db: &'db dyn HirAnalysisDb) -> Result<(), &'static str> {
        match self {
            Self::Type(handle) => handle.validate(db),
            Self::Variant(handle) => handle.validate(db),
            Self::Field(handle) => handle.validate(db),
            Self::Ident(handle) => handle.validate(db),
        }
    }
}

/// Verify that a `SemConstValue::Meta` carries its canonical compiler-issued
/// carrier type and valid payload.
pub fn verify_meta_value<'db>(
    db: &'db dyn HirAnalysisDb,
    ty: TyId<'db>,
    value: MetaValue<'db>,
) -> Result<(), &'static str> {
    let expected = resolve_lib_type_path(db, value.scope(db), value.carrier_path())
        .ok_or("missing core::meta carrier type")?;
    if ty != expected {
        return Err("compile-time metadata carrier type mismatch");
    }
    value.validate(db)
}

/// Whether every compile-time metadata carrier leaf inside `value` is a valid
/// compiler-issued `SemConstValue::Meta` value (and never a forged aggregate).
pub fn issued_metadata_leaves<'db>(db: &'db dyn HirAnalysisDb, value: SemConstId<'db>) -> bool {
    match value.value(db) {
        SemConstValue::Meta { ty, value } => verify_meta_value(db, *ty, *value).is_ok(),
        SemConstValue::ItemCode { ty, code } => {
            code_kind_from_ty(db, *ty) == Some(code.kind()) && code.validate(db).is_ok()
        }
        SemConstValue::Unit | SemConstValue::Scalar { .. } => true,
        SemConstValue::Description(..) => false,
        SemConstValue::Tuple { elems, .. } | SemConstValue::Array { elems, .. } => elems
            .iter()
            .copied()
            .all(|elem| issued_metadata_leaves(db, elem)),
        SemConstValue::Struct { ty, fields } | SemConstValue::Enum { ty, fields, .. } => {
            !is_canonical_meta_carrier_ty(db, *ty)
                && fields
                    .iter()
                    .copied()
                    .all(|field| issued_metadata_leaves(db, field))
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReflectionError<'db> {
    NotConcrete,
    InvalidType,
    TypeParameter,
    NotProduct,
    NotEnum,
    NotAuthored,
    InvalidField,
    InvisibleType,
    InvisibleField,
    InvisibleVariant,
    FieldOutOfBounds,
    VariantOutOfBounds,
    PendingProvider(crate::hir_def::ImplTrait<'db>),
    PendingModule {
        cause: PendingModule<'db>,
        read: Option<DynLazySpan<'db>>,
    },
}

impl ReflectionError<'_> {
    pub fn message(self) -> &'static str {
        match self {
            Self::NotConcrete => "reflection requires a concrete `*`-kinded type",
            Self::InvalidType => "reflected type is invalid",
            Self::TypeParameter => "cannot structurally inspect an abstract type parameter",
            Self::NotProduct => "expected a struct or tuple type with fields",
            Self::NotEnum => "expected an enum type with variants",
            Self::NotAuthored => "reflection requires an authored type declaration",
            Self::InvalidField => "reflected type contains an invalid field type",
            Self::InvisibleType => "reflected type is not visible from the request",
            Self::InvisibleField => "reflected type has a field not visible from the request",
            Self::InvisibleVariant => "reflected enum has a variant not visible from the request",
            Self::FieldOutOfBounds => "field index out of bounds",
            Self::VariantOutOfBounds => "variant index out of bounds",
            Self::PendingModule { .. } => "generation depends on pending module",
            Self::PendingProvider(_) => {
                "cannot structurally inspect a type whose definition depends on an unfinished derive interface; defer this read to the generated body or author the associated type explicitly"
            }
        }
    }
}

/// Authorized structural classification of a `TypeHandle`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructuralShape<'db> {
    Struct(Struct<'db>),
    Enum(Enum<'db>),
    Tuple(usize),
    Other,
}

fn structural_declaration_is_available<'db>(
    db: &'db dyn HirAnalysisDb,
    item: ItemKind<'db>,
    requester: ScopeId<'db>,
    is_authored: bool,
) -> bool {
    if ModuleItemOrigin::for_item(db, item).is_some() {
        crate::lower::completed_decl_ref(db, item, requester).is_some()
    } else {
        is_authored
    }
}

fn check_reflected_field_type<'db>(
    db: &'db dyn HirAnalysisDb,
    ty: TyId<'db>,
    read: impl FnOnce() -> DynLazySpan<'db>,
) -> Result<(), ReflectionError<'db>> {
    use crate::analysis::ty::{ty_def::InvalidCause, ty_error::first_invalid_ty_cause};
    if !ty.has_invalid(db) {
        return Ok(());
    }
    let error = match first_invalid_ty_cause(db, ty) {
        Some(InvalidCause::PendingModule { cause, .. }) => ReflectionError::PendingModule {
            cause,
            read: Some(read()),
        },
        Some(InvalidCause::ConstEvalPendingProvider { request, .. }) => {
            ReflectionError::PendingProvider(request)
        }
        _ => ReflectionError::InvalidField,
    };
    Err(error)
}

/// Single authoritative structural check for all reflection operations.
///
/// Checks that `handle.ty()` is a concrete, valid, non-parameter `*`-kinded
/// type, and for available structs/enums verifies that the type, every variant,
/// and every field is visible from `handle.requesting_scope()` and has a valid
/// instantiated field type.
pub fn authorize_structural_reflection<'db>(
    db: &'db dyn HirAnalysisDb,
    handle: TypeHandle<'db>,
) -> Result<StructuralShape<'db>, ReflectionError<'db>> {
    let ty = handle.ty();
    let requesting_scope = handle.requesting_scope();
    if ty.has_invalid(db) {
        return Err(ReflectionError::InvalidType);
    }
    if !ty.is_star_kind(db) {
        return Err(ReflectionError::NotConcrete);
    }
    match ty.data(db) {
        TyData::TyParam(_) => return Err(ReflectionError::TypeParameter),
        TyData::AssocTy(_) | TyData::QualifiedTy(_) => {
            if let Some(pending) = crate::analysis::ty::normalize::pending_trait_read(
                db,
                requesting_scope,
                crate::analysis::ty::trait_resolution::PredicateListId::empty_list(db),
                ty,
            ) {
                use crate::analysis::ty::trait_resolution::PendingTraitRead;
                return Err(match pending {
                    PendingTraitRead::Derive(request) => ReflectionError::PendingProvider(request),
                    PendingTraitRead::Module(read) => ReflectionError::PendingModule {
                        cause: read.cause(db).clone(),
                        read: None,
                    },
                });
            }
            return Err(ReflectionError::NotConcrete);
        }
        TyData::TyVar(_) => {
            return Err(ReflectionError::NotConcrete);
        }
        _ => {}
    }
    // OWED D2: not yet supported. A computed type application is refused like a
    // projection instead of being read as an opaque scalar. The destination is
    // to normalize the handle first, for projections and computed applications
    // alike, so that the application opens as the type it computes.
    if crate::analysis::ty::type_fn::as_computed_application(db, ty).is_some() {
        return Err(ReflectionError::NotConcrete);
    }
    let (base, args) = ty.decompose_ty_app(db);
    match base.data(db) {
        TyData::TyBase(TyBase::Adt(adt)) => match adt.adt_ref(db) {
            AdtRef::Struct(s) => {
                if !structural_declaration_is_available(
                    db,
                    s.into(),
                    requesting_scope,
                    s.origin(db).is_authored(),
                ) {
                    return Err(ReflectionError::NotAuthored);
                }
                if !is_scope_visible_from(db, s.scope(), requesting_scope) {
                    return Err(ReflectionError::InvisibleType);
                }
                let count = s.hir_fields(db).data(db).len();
                for i in 0..count {
                    if !is_scope_visible_from(
                        db,
                        ScopeId::Field(FieldParent::Struct(s), i as u16),
                        requesting_scope,
                    ) {
                        return Err(ReflectionError::InvisibleField);
                    }
                }
                for i in 0..count {
                    check_reflected_field_type(
                        db,
                        instantiate_adt_field_shape(db, *adt, 0, i, args),
                        || adt.variant_ty_span(db, 0, i),
                    )?;
                }
                Ok(StructuralShape::Struct(s))
            }
            AdtRef::Enum(e) => {
                if !structural_declaration_is_available(
                    db,
                    e.into(),
                    requesting_scope,
                    matches!(e.origin(db), HirOrigin::Raw(_)),
                ) {
                    return Err(ReflectionError::NotAuthored);
                }
                if !is_scope_visible_from(db, e.scope(), requesting_scope) {
                    return Err(ReflectionError::InvisibleType);
                }
                let variants = e.variants_list(db).data(db);
                for (v_idx, variant) in variants.iter().enumerate() {
                    if !is_scope_visible_from(
                        db,
                        ScopeId::Variant(EnumVariant::new(e, v_idx)),
                        requesting_scope,
                    ) {
                        return Err(ReflectionError::InvisibleVariant);
                    }
                    if let VariantKind::Record(fields) = variant.kind {
                        for f_idx in 0..fields.data(db).len() {
                            if !is_scope_visible_from(
                                db,
                                ScopeId::Field(
                                    FieldParent::Variant(EnumVariant::new(e, v_idx)),
                                    f_idx as u16,
                                ),
                                requesting_scope,
                            ) {
                                return Err(ReflectionError::InvisibleField);
                            }
                        }
                    }
                }
                for (v_idx, fields) in adt.fields(db).iter().enumerate() {
                    for f_idx in 0..fields.num_types() {
                        check_reflected_field_type(
                            db,
                            instantiate_adt_field_shape(db, *adt, v_idx, f_idx, args),
                            || adt.variant_ty_span(db, v_idx, f_idx),
                        )?;
                    }
                }
                Ok(StructuralShape::Enum(e))
            }
        },
        TyData::TyBase(TyBase::Prim(PrimTy::Tuple(arity))) => {
            if args.len() != *arity {
                return Err(ReflectionError::NotConcrete);
            }
            if args.iter().any(|elem| elem.has_invalid(db)) {
                return Err(ReflectionError::InvalidField);
            }
            Ok(StructuralShape::Tuple(*arity))
        }
        TyData::TyBase(_) | TyData::Never => Ok(StructuralShape::Other),
        _ => Err(ReflectionError::NotConcrete),
    }
}

impl<'db> TypeHandle<'db> {
    /// Issue a subject `Type` handle for `requesting_scope`.
    /// Carrying or splicing a `Type` identity does not open its structure;
    /// structural authority is checked lazily when opening a view.
    pub fn for_subject(
        db: &'db dyn HirAnalysisDb,
        ty: TyId<'db>,
        requesting_scope: ScopeId<'db>,
    ) -> Result<Self, ReflectionError<'db>> {
        if ty.has_invalid(db) {
            return Err(ReflectionError::InvalidType);
        }
        Ok(Self {
            ty,
            requesting_scope,
            origin: TypeOrigin::Subject,
        })
    }

    /// Issue a `Type` handle for `core::meta::type_of<T>()`.
    /// Does not require `T` to be structurally inspectable (e.g. `T` may be a
    /// type parameter or an unreduced projection); structural queries authorize
    /// lazily on demand.
    pub fn for_type_of(
        db: &'db dyn HirAnalysisDb,
        ty: TyId<'db>,
        requesting_scope: ScopeId<'db>,
        call_scope: ScopeId<'db>,
    ) -> Result<Self, ReflectionError<'db>> {
        if ty.has_invalid(db) {
            return Err(ReflectionError::InvalidType);
        }
        Ok(Self {
            ty,
            requesting_scope,
            origin: TypeOrigin::TypeOf { scope: call_scope },
        })
    }

    pub fn ty(self) -> TyId<'db> {
        self.ty
    }

    pub fn requesting_scope(self) -> ScopeId<'db> {
        self.requesting_scope
    }

    pub fn origin(self) -> TypeOrigin<'db> {
        self.origin
    }

    pub fn validate(self, db: &'db dyn HirAnalysisDb) -> Result<(), &'static str> {
        if self.ty.has_invalid(db) {
            return Err("type handle contains an invalid type");
        }
        Ok(())
    }

    pub fn is_struct(self, db: &'db dyn HirAnalysisDb) -> Result<bool, ReflectionError<'db>> {
        Ok(matches!(
            authorize_structural_reflection(db, self)?,
            StructuralShape::Struct(_)
        ))
    }

    pub fn is_enum(self, db: &'db dyn HirAnalysisDb) -> Result<bool, ReflectionError<'db>> {
        Ok(matches!(
            authorize_structural_reflection(db, self)?,
            StructuralShape::Enum(_)
        ))
    }

    pub fn is_tuple(self, db: &'db dyn HirAnalysisDb) -> Result<bool, ReflectionError<'db>> {
        Ok(matches!(
            authorize_structural_reflection(db, self)?,
            StructuralShape::Tuple(_)
        ))
    }

    pub fn field_count(self, db: &'db dyn HirAnalysisDb) -> Result<usize, ReflectionError<'db>> {
        match authorize_structural_reflection(db, self)? {
            StructuralShape::Struct(s) => Ok(s.hir_fields(db).data(db).len()),
            StructuralShape::Tuple(arity) => Ok(arity),
            StructuralShape::Enum(_) | StructuralShape::Other => Err(ReflectionError::NotProduct),
        }
    }

    pub fn field(
        self,
        db: &'db dyn HirAnalysisDb,
        index: usize,
    ) -> Result<FieldHandle<'db>, ReflectionError<'db>> {
        match authorize_structural_reflection(db, self)? {
            StructuralShape::Struct(s) => {
                if index >= s.hir_fields(db).data(db).len() {
                    return Err(ReflectionError::FieldOutOfBounds);
                }
                Ok(FieldHandle {
                    owner: FieldOwner::Struct {
                        owner: self,
                        struct_: s,
                    },
                    index,
                })
            }
            StructuralShape::Tuple(arity) => {
                if index >= arity {
                    return Err(ReflectionError::FieldOutOfBounds);
                }
                Ok(FieldHandle {
                    owner: FieldOwner::Tuple { owner: self, arity },
                    index,
                })
            }
            StructuralShape::Enum(_) | StructuralShape::Other => Err(ReflectionError::NotProduct),
        }
    }

    pub fn variant_count(self, db: &'db dyn HirAnalysisDb) -> Result<usize, ReflectionError<'db>> {
        match authorize_structural_reflection(db, self)? {
            StructuralShape::Enum(e) => Ok(e.variants_list(db).data(db).len()),
            _ => Err(ReflectionError::NotEnum),
        }
    }

    pub fn variant(
        self,
        db: &'db dyn HirAnalysisDb,
        index: usize,
    ) -> Result<VariantHandle<'db>, ReflectionError<'db>> {
        let StructuralShape::Enum(e) = authorize_structural_reflection(db, self)? else {
            return Err(ReflectionError::NotEnum);
        };
        if index >= e.variants_list(db).data(db).len() {
            return Err(ReflectionError::VariantOutOfBounds);
        }
        Ok(VariantHandle {
            owner: self,
            enum_: e,
            index,
        })
    }
}

impl<'db> VariantHandle<'db> {
    pub fn owner(self) -> TypeHandle<'db> {
        self.owner
    }

    pub fn enum_def(self) -> Enum<'db> {
        self.enum_
    }

    pub fn index(self) -> usize {
        self.index
    }

    pub fn kind(self, db: &'db dyn HirAnalysisDb) -> VariantKind<'db> {
        self.enum_.variants_list(db).data(db)[self.index].kind
    }

    pub fn is_unit(self, db: &'db dyn HirAnalysisDb) -> bool {
        matches!(self.kind(db), VariantKind::Unit)
    }

    pub fn is_tuple(self, db: &'db dyn HirAnalysisDb) -> bool {
        matches!(self.kind(db), VariantKind::Tuple(_))
    }

    pub fn is_record(self, db: &'db dyn HirAnalysisDb) -> bool {
        matches!(self.kind(db), VariantKind::Record(_))
    }

    pub fn field_count(self, db: &'db dyn HirAnalysisDb) -> usize {
        match self.kind(db) {
            VariantKind::Unit => 0,
            VariantKind::Tuple(elems) => elems.data(db).len(),
            VariantKind::Record(fields) => fields.data(db).len(),
        }
    }

    pub fn field(
        self,
        db: &'db dyn HirAnalysisDb,
        index: usize,
    ) -> Result<FieldHandle<'db>, ReflectionError<'db>> {
        if index >= self.field_count(db) {
            return Err(ReflectionError::FieldOutOfBounds);
        }
        Ok(FieldHandle {
            owner: FieldOwner::Variant(self),
            index,
        })
    }

    pub fn validate(self, db: &'db dyn HirAnalysisDb) -> Result<(), &'static str> {
        self.owner
            .variant(db, self.index)
            .map_err(|e| e.message())?;
        Ok(())
    }
}

impl<'db> FieldHandle<'db> {
    pub fn owner(self) -> FieldOwner<'db> {
        self.owner
    }

    pub fn owner_type(self) -> TypeHandle<'db> {
        match self.owner {
            FieldOwner::Struct { owner, .. } | FieldOwner::Tuple { owner, .. } => owner,
            FieldOwner::Variant(variant) => variant.owner(),
        }
    }

    pub fn index(self) -> usize {
        self.index
    }

    pub fn name(self, db: &'db dyn HirAnalysisDb) -> Option<IdentId<'db>> {
        match self.owner {
            FieldOwner::Struct { struct_, .. } => struct_
                .hir_fields(db)
                .data(db)
                .get(self.index)
                .and_then(|field| field.name.to_opt()),
            FieldOwner::Tuple { .. } => None,
            FieldOwner::Variant(variant) => match variant.kind(db) {
                VariantKind::Record(fields) => fields
                    .data(db)
                    .get(self.index)
                    .and_then(|field| field.name.to_opt()),
                VariantKind::Unit | VariantKind::Tuple(_) => None,
            },
        }
    }

    /// Instantiated type of this field.
    pub fn ty(self, db: &'db dyn HirAnalysisDb) -> TyId<'db> {
        match self.owner {
            FieldOwner::Struct { owner, .. } => {
                let (base, args) = owner.ty().decompose_ty_app(db);
                let TyData::TyBase(TyBase::Adt(adt)) = base.data(db) else {
                    unreachable!("validated struct field has ADT owner");
                };
                instantiate_adt_field_shape(db, *adt, 0, self.index, args)
            }
            FieldOwner::Tuple { owner, .. } => owner.ty().decompose_ty_app(db).1[self.index],
            FieldOwner::Variant(variant) => {
                let (base, args) = variant.owner().ty().decompose_ty_app(db);
                let TyData::TyBase(TyBase::Adt(adt)) = base.data(db) else {
                    unreachable!("validated variant field has ADT owner");
                };
                instantiate_adt_field_shape(db, *adt, variant.index(), self.index, args)
            }
        }
    }

    /// Obtain the compiler-issued `core::meta::Type` handle for this field's type,
    /// retaining authored field provenance and requesting scope.
    pub fn field_type(self, db: &'db dyn HirAnalysisDb) -> TypeHandle<'db> {
        let owner_ty = self.owner_type().ty();
        let (declared, variant_index) = match self.owner {
            FieldOwner::Struct { struct_, .. } => (Some(DeclaredOwner::Struct(struct_)), None),
            FieldOwner::Tuple { .. } => (None, None),
            FieldOwner::Variant(variant) => (
                Some(DeclaredOwner::Enum(variant.enum_def())),
                Some(variant.index()),
            ),
        };
        TypeHandle {
            ty: self.ty(db),
            requesting_scope: self.owner_type().requesting_scope(),
            origin: TypeOrigin::FieldOf(FieldProvenance {
                owner_ty,
                declared,
                variant_index,
                field_index: self.index,
            }),
        }
    }

    pub fn validate(self, db: &'db dyn HirAnalysisDb) -> Result<(), &'static str> {
        match self.owner {
            FieldOwner::Struct { owner, .. } | FieldOwner::Tuple { owner, .. } => {
                owner.field(db, self.index).map_err(|e| e.message())?;
            }
            FieldOwner::Variant(variant) => {
                variant.validate(db)?;
                variant.field(db, self.index).map_err(|e| e.message())?;
            }
        }
        Ok(())
    }
}

/// Whether `ty` is concrete except for parameters owned by `header`.
pub(crate) fn ground_over_header<'db>(
    db: &'db dyn HirAnalysisDb,
    ty: TyId<'db>,
    header: Option<ScopeId<'db>>,
) -> bool {
    if ty.has_invalid(db) {
        return false;
    }
    match ty.data(db) {
        TyData::TyVar(_) | TyData::AssocTy(_) | TyData::Invalid(_) => false,
        TyData::TyParam(param) => header.is_some_and(|owner| param.owner == owner),
        TyData::ConstTy(const_ty) => match const_ty.data(db) {
            ConstTyData::Value(verified) => matches!(
                verified.value().value(db),
                SemConstValue::Scalar {
                    value: SemConstScalar::Int { .. } | SemConstScalar::Bool(_),
                    ..
                }
            ),
            ConstTyData::TyParam(param, _) => header.is_some_and(|owner| param.owner == owner),
            _ => false,
        },
        TyData::TyApp(lhs, rhs) => {
            ground_over_header(db, *lhs, header) && ground_over_header(db, *rhs, header)
        }
        TyData::TyBase(_) | TyData::Never => true,
        TyData::QualifiedTy(_) => false,
    }
}

fn adt_is_identity_over_own_params<'db>(db: &'db dyn HirAnalysisDb, ty: TyId<'db>) -> bool {
    let (base, args) = ty.decompose_ty_app(db);
    let TyData::TyBase(TyBase::Adt(adt)) = base.data(db) else {
        return false;
    };
    args == adt.params(db)
}

fn freeze_decl_ref<'db>(
    db: &'db dyn HirAnalysisDb,
    owner: DeclaredOwner<'db>,
    requester: ScopeId<'db>,
) -> Result<
    (
        common::generation::FrozenDeclKind,
        common::generation::FrozenDeclRef,
    ),
    &'static str,
> {
    use common::generation::{FrozenDeclKind, FrozenDeclRef};
    let (kind, item) = match owner {
        DeclaredOwner::Struct(s) => (FrozenDeclKind::Struct, s.into()),
        DeclaredOwner::Enum(e) => (FrozenDeclKind::Enum, e.into()),
    };
    if ModuleItemOrigin::for_item(db, item).is_some() {
        return crate::lower::completed_decl_ref(db, item, requester)
            .map(|decl| (kind, decl))
            .ok_or("reflected declaration is not in a completed dependency");
    }
    match owner {
        DeclaredOwner::Struct(s) => {
            let top_mod = s.top_mod(db);
            let root = crate::lower::top_mod_ast(db, top_mod);
            let range = s
                .origin(db)
                .authored_range(root.syntax())
                .ok_or("struct declaration is not authored")?;
            let file = top_mod
                .file(db)
                .url(db)
                .ok_or("struct declaration has no source URL")?;
            Ok((
                FrozenDeclKind::Struct,
                FrozenDeclRef::Authored { file, range },
            ))
        }
        DeclaredOwner::Enum(e) => {
            let top_mod = e.top_mod(db);
            let root = crate::lower::top_mod_ast(db, top_mod);
            let HirOrigin::Raw(ptr) = e.origin(db) else {
                return Err("enum declaration is not authored");
            };
            let range = ptr.to_node(root.syntax()).syntax().text_range();
            let file = top_mod
                .file(db)
                .url(db)
                .ok_or("enum declaration has no source URL")?;
            Ok((
                FrozenDeclKind::Enum,
                FrozenDeclRef::Authored { file, range },
            ))
        }
    }
}

fn freeze_trait_decl_ref<'db>(
    db: &'db dyn HirAnalysisDb,
    trait_: crate::hir_def::Trait<'db>,
    requester: ScopeId<'db>,
) -> Result<common::generation::FrozenDeclRef, &'static str> {
    if ModuleItemOrigin::for_item(db, trait_.into()).is_some() {
        return crate::lower::completed_decl_ref(db, trait_.into(), requester)
            .ok_or("reflected trait is not in a completed dependency");
    }
    let top_mod = trait_.top_mod(db);
    let root = crate::lower::top_mod_ast(db, top_mod);
    let HirOrigin::Raw(ptr) = trait_.origin(db) else {
        return Err("trait declaration is not authored");
    };
    let range = ptr.to_node(root.syntax()).syntax().text_range();
    let file = top_mod
        .file(db)
        .url(db)
        .ok_or("trait declaration has no source URL")?;
    Ok(common::generation::FrozenDeclRef::Authored { file, range })
}

fn header_param_index<'db>(
    db: &'db dyn HirAnalysisDb,
    param: &TyParam<'db>,
    header: Option<ScopeId<'db>>,
) -> Option<usize> {
    if param.is_implicit() {
        return None;
    }
    if let Some(owner) = header {
        return (param.owner == owner).then(|| param.original_idx(db));
    }
    match param.scope(db) {
        ScopeId::GenericParam(crate::hir_def::ItemKind::ImplTrait(_), index) => {
            Some(index as usize)
        }
        _ => None,
    }
}

fn freeze_scalar<'db>(
    db: &'db dyn HirAnalysisDb,
    ty: TyId<'db>,
    scalar: &SemConstScalar,
) -> Result<common::generation::FrozenScalar, &'static str> {
    use common::generation::FrozenScalar;
    match scalar {
        SemConstScalar::Bool(value) => Ok(FrozenScalar::Bool(*value)),
        SemConstScalar::Int { value } => {
            let TyData::TyBase(TyBase::Prim(primitive)) = ty.data(db) else {
                return Err("integer splice must have a completed primitive type");
            };
            if !primitive.is_integral() {
                return Err("integer splice must have a completed primitive type");
            }
            let hir_primitive = crate::hir_def::prim_ty::PrimTy::all_types()
                .iter()
                .find(|candidate| TyBase::from(**candidate) == TyBase::Prim(*primitive))
                .expect("integral semantic primitive has a HIR primitive");
            let primitive = hir_primitive.name(db).data(db).to_string();
            let (sign, bytes) = value.to_bytes_be();
            Ok(FrozenScalar::Int {
                negative: sign == Sign::Minus,
                bytes,
                primitive,
            })
        }
        SemConstScalar::Bytes(_) => {
            Err("bounded output copying supports boolean and integer splices")
        }
    }
}

fn freeze_generic_arg<'db>(
    db: &'db dyn HirAnalysisDb,
    arg: TyId<'db>,
    header: Option<ScopeId<'db>>,
    requester: ScopeId<'db>,
    sink: &mut EvidenceSink<'db>,
) -> Result<common::generation::FrozenGenericArg, &'static str> {
    use common::generation::{FrozenConst, FrozenGenericArg};
    if let TyData::ConstTy(const_ty) = arg.data(db) {
        let frozen = match const_ty.data(db) {
            ConstTyData::TyParam(param, _) => {
                let idx = header_param_index(db, param, header)
                    .ok_or("const generic parameter does not belong to the requesting header")?;
                FrozenConst::HeaderParam(idx)
            }
            _ => {
                // The frozen value is handed to the provider's request, so the
                // evidence of computing it goes to the sink that the request
                // header's judgment reads.
                let evaluated = const_ty.evaluate_into(db, sink, None);
                let ConstTyData::Value(verified) = evaluated.data(db) else {
                    return Err("const generic argument must be evaluated or a header parameter");
                };
                match verified.value().value(db) {
                    SemConstValue::Scalar { ty, value } => {
                        FrozenConst::Value(freeze_scalar(db, *ty, value)?)
                    }
                    _ => {
                        return Err("const generic argument must be a boolean or integer scalar");
                    }
                }
            }
        };
        return Ok(FrozenGenericArg::Const(frozen));
    }
    Ok(FrozenGenericArg::Type(freeze_raw_ty(
        db, arg, header, requester, sink,
    )?))
}

/// Freeze a raw `TyId` into a stage-independent `FrozenTy`.
pub(crate) fn freeze_raw_ty<'db>(
    db: &'db dyn HirAnalysisDb,
    ty: TyId<'db>,
    header: Option<ScopeId<'db>>,
    requester: ScopeId<'db>,
    sink: &mut EvidenceSink<'db>,
) -> Result<common::generation::FrozenTy, &'static str> {
    use crate::analysis::ty::AddressSpace;
    use common::generation::FrozenTy;
    if ty.has_invalid(db) {
        return Err("cannot freeze an invalid type");
    }
    match ty.data(db) {
        TyData::TyParam(param) => {
            let idx = header_param_index(db, param, header)
                .ok_or("type parameter does not belong to the requesting header")?;
            return Ok(FrozenTy::HeaderParam(idx));
        }
        TyData::Never => return Ok(FrozenTy::Never),
        TyData::AssocTy(assoc) => {
            let trait_decl = freeze_trait_decl_ref(db, assoc.trait_.def(db), requester)?;
            let args = assoc.trait_.args(db);
            let Some((&self_ty, rest)) = args.split_first() else {
                return Err("associated type projection has no self type");
            };
            let frozen_self = freeze_raw_ty(db, self_ty, header, requester, sink)?;
            let frozen_args = rest
                .iter()
                .map(|&arg| freeze_generic_arg(db, arg, header, requester, sink))
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(FrozenTy::AssocTy {
                self_ty: Box::new(frozen_self),
                trait_decl,
                trait_args: frozen_args,
                name: assoc.name.data(db).to_string(),
            });
        }
        _ => {}
    }
    let (base, args) = ty.decompose_ty_app(db);
    match base.data(db) {
        TyData::TyBase(TyBase::Adt(adt)) => {
            let owner = match adt.adt_ref(db) {
                AdtRef::Struct(s) => DeclaredOwner::Struct(s),
                AdtRef::Enum(e) => DeclaredOwner::Enum(e),
            };
            let (kind, decl) = freeze_decl_ref(db, owner, requester)?;
            let frozen_args = if args == adt.params(db) && header.is_none() {
                None
            } else {
                Some(
                    args.iter()
                        .map(|&arg| freeze_generic_arg(db, arg, header, requester, sink))
                        .collect::<Result<Vec<_>, _>>()?,
                )
            };
            Ok(FrozenTy::Declared {
                kind,
                decl,
                args: frozen_args,
            })
        }
        TyData::TyBase(TyBase::Prim(PrimTy::Tuple(_))) => Ok(FrozenTy::Tuple(
            args.iter()
                .map(|&elem| freeze_raw_ty(db, elem, header, requester, sink))
                .collect::<Result<Vec<_>, _>>()?,
        )),
        TyData::TyBase(TyBase::Prim(PrimTy::Array)) => {
            let [elem, len_ty] = args else {
                return Err("array type must carry element and length");
            };
            let len = match freeze_generic_arg(db, *len_ty, header, requester, sink)? {
                common::generation::FrozenGenericArg::Const(c) => c,
                _ => return Err("array length must be a constant"),
            };
            Ok(FrozenTy::Array {
                elem: Box::new(freeze_raw_ty(db, *elem, header, requester, sink)?),
                len,
            })
        }
        TyData::TyBase(TyBase::Prim(PrimTy::Ptr(AddressSpace::Memory))) => {
            let [inner] = args else {
                return Err("pointer type must carry target type");
            };
            Ok(FrozenTy::Ptr(Box::new(freeze_raw_ty(
                db, *inner, header, requester, sink,
            )?)))
        }
        TyData::TyBase(TyBase::Prim(prim)) => {
            let hir_primitive = crate::hir_def::prim_ty::PrimTy::all_types()
                .iter()
                .find(|candidate| TyBase::from(**candidate) == TyBase::Prim(*prim))
                .ok_or("mode or unsupported primitive type cannot be frozen directly")?;
            let frozen_args = args
                .iter()
                .map(|&arg| freeze_generic_arg(db, arg, header, requester, sink))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(FrozenTy::Primitive {
                name: hir_primitive.name(db).data(db).to_string(),
                args: frozen_args,
            })
        }
        _ => Err("reflected type cannot be frozen into generated code"),
    }
}

/// Freeze a compiler-issued `TypeHandle` into a `FrozenTy`, preserving declared
/// field syntax when the field's owner is uninstantiated over its own parameters.
pub(crate) fn freeze_type_handle<'db>(
    db: &'db dyn HirAnalysisDb,
    handle: TypeHandle<'db>,
    header: Option<ScopeId<'db>>,
    sink: &mut EvidenceSink<'db>,
) -> Result<common::generation::FrozenTy, &'static str> {
    if let TypeOrigin::FieldOf(prov) = handle.origin()
        && let Some(declared) = prov.declared
        && adt_is_identity_over_own_params(db, prov.owner_ty)
    {
        let (owner_kind, decl) = freeze_decl_ref(db, declared, handle.requesting_scope())?;
        return Ok(common::generation::FrozenTy::AuthoredField {
            owner_kind,
            decl,
            variant_index: prov.variant_index,
            field_index: prov.field_index,
        });
    }
    freeze_raw_ty(db, handle.ty(), header, handle.requesting_scope(), sink)
}

/// Freeze a `VariantHandle` into a `FrozenVariantRef`.
pub(crate) fn freeze_variant_handle<'db>(
    db: &'db dyn HirAnalysisDb,
    handle: VariantHandle<'db>,
    header: Option<ScopeId<'db>>,
    sink: &mut EvidenceSink<'db>,
) -> Result<common::generation::FrozenVariantRef, &'static str> {
    let requester = handle.owner().requesting_scope();
    let (_, decl) = freeze_decl_ref(db, DeclaredOwner::Enum(handle.enum_def()), requester)?;
    let (_, raw_args) = handle.owner().ty().decompose_ty_app(db);
    let args = if adt_is_identity_over_own_params(db, handle.owner().ty()) && header.is_none() {
        None
    } else {
        Some(
            raw_args
                .iter()
                .map(|&arg| freeze_generic_arg(db, arg, header, requester, sink))
                .collect::<Result<Vec<_>, _>>()?,
        )
    };
    Ok(common::generation::FrozenVariantRef {
        decl,
        args,
        variant_index: handle.index(),
    })
}

/// Freeze a `FieldHandle` into a `FrozenFieldRef`.
pub(crate) fn freeze_field_handle<'db>(
    db: &'db dyn HirAnalysisDb,
    handle: FieldHandle<'db>,
    header: Option<ScopeId<'db>>,
    sink: &mut EvidenceSink<'db>,
) -> Result<common::generation::FrozenFieldRef, &'static str> {
    use common::generation::{FrozenFieldOwner, FrozenFieldRef};
    let requester = handle.owner_type().requesting_scope();
    let owner = match handle.owner() {
        FieldOwner::Struct { owner, struct_ } => {
            let (_, decl) = freeze_decl_ref(db, DeclaredOwner::Struct(struct_), requester)?;
            let (_, raw_args) = owner.ty().decompose_ty_app(db);
            let args = if adt_is_identity_over_own_params(db, owner.ty()) && header.is_none() {
                None
            } else {
                Some(
                    raw_args
                        .iter()
                        .map(|&arg| freeze_generic_arg(db, arg, header, requester, sink))
                        .collect::<Result<Vec<_>, _>>()?,
                )
            };
            FrozenFieldOwner::Struct { decl, args }
        }
        FieldOwner::Tuple { owner, .. } => {
            let (_, raw_args) = owner.ty().decompose_ty_app(db);
            let elems = raw_args
                .iter()
                .map(|&elem| freeze_raw_ty(db, elem, header, requester, sink))
                .collect::<Result<Vec<_>, _>>()?;
            FrozenFieldOwner::Tuple(elems)
        }
        FieldOwner::Variant(variant) => {
            FrozenFieldOwner::Variant(freeze_variant_handle(db, variant, header, sink)?)
        }
    };
    Ok(FrozenFieldRef {
        owner,
        index: handle.index(),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuoteHoleNode {
    node: parser::SyntaxNode,
}

impl QuoteHoleNode {
    pub(crate) fn is_hole_kind(kind: parser::SyntaxKind) -> bool {
        use parser::SyntaxKind::*;
        matches!(
            kind,
            QuoteHole | QuoteHoleExpr | QuoteHolePat | QuoteHoleArm | QuoteHoleType
        )
    }

    pub(crate) fn syntax(&self) -> &parser::SyntaxNode {
        &self.node
    }

    pub(crate) fn value(&self) -> Option<ast::Expr> {
        self.node.children().find_map(ast::Expr::cast)
    }

    /// Whether this is a list splice `${..xs}`.
    pub(crate) fn is_spread(&self) -> bool {
        self.node
            .children_with_tokens()
            .any(|child| child.kind() == parser::SyntaxKind::Dot2)
    }
}

fn producer_block_range(quote: &ast::QuoteExpr) -> Option<parser::TextRange> {
    let block = quote.syntax().ancestors().find_map(ast::BlockExpr::cast)?;
    let block_node = block
        .syntax()
        .parent()
        .filter(|parent| ast::UnsafeExpr::can_cast(parent.kind()))
        .unwrap_or_else(|| block.syntax().clone());
    Some(block_node.text_range())
}

fn is_all_code_hole_block<'db>(
    db: &'db dyn HirAnalysisDb,
    quote: &ast::QuoteExpr,
    holes: &[SemConstId<'db>],
    expected_kind: common::generation::FrozenCodeKind,
) -> bool {
    let Some(block) = quote.body() else {
        return false;
    };
    let stmts = block.stmts().collect::<Vec<_>>();
    !stmts.is_empty()
        && block.items().next().is_none()
        && stmts.len() == holes.len()
        && stmts.iter().all(|stmt| {
            matches!(
                stmt.kind(),
                ast::StmtKind::Expr(expr)
                    if expr
                        .expr()
                        .is_some_and(|e| matches!(e.kind(), ast::ExprKind::QuoteHole(_)))
            )
        })
        && holes.iter().all(|hole| {
            matches!(
                hole.value(db),
                SemConstValue::ItemCode { code, .. } if code.kind() == expected_kind
            )
        })
}

/// What a hole of a quotation stands for, shared by early type checking and
/// compile-time construction so refused splices agree across both stages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HoleSlot {
    Type {
        allows_name: bool,
    },
    Name,
    /// A list splice `${..ts}` in a type list.
    TySpread,
    /// A list splice `${..xs}` in an expression list.
    InitSpread,
    DeclarationSpread(common::generation::FrozenCodeKind),
    Pat,
    Arm,
    Where,
    Items,
    Member,
    Whole(common::generation::FrozenCodeKind),
    PatExpr,
    Expr {
        multi_entry_block: bool,
    },
}

pub(crate) fn hole_slot(
    quote: &ast::QuoteExpr,
    syntax_hole: &QuoteHoleNode,
    kind: common::generation::FrozenCodeKind,
) -> Result<HoleSlot, &'static str> {
    use common::generation::FrozenCodeKind;
    Ok(match syntax_hole.syntax().kind() {
        parser::SyntaxKind::QuoteHoleType if syntax_hole.is_spread() => HoleSlot::TySpread,
        parser::SyntaxKind::QuoteHoleType => HoleSlot::Type {
            allows_name: matches!(
                kind,
                FrozenCodeKind::Item
                    | FrozenCodeKind::Params
                    | FrozenCodeKind::Fields
                    | FrozenCodeKind::PatFields
                    | FrozenCodeKind::Variants
                    | FrozenCodeKind::MsgVariants
                    | FrozenCodeKind::RecvArms
                    | FrozenCodeKind::Uses
                    | FrozenCodeKind::Stmts
            ),
        },
        parser::SyntaxKind::QuoteHolePat => HoleSlot::Pat,
        parser::SyntaxKind::QuoteHoleArm => HoleSlot::Arm,
        parser::SyntaxKind::QuoteHole => match syntax_hole.syntax().parent().map(|p| p.kind()) {
            Some(parser::SyntaxKind::WhereClause) => HoleSlot::Where,
            Some(parser::SyntaxKind::BlockExpr) if syntax_hole.is_spread() => {
                HoleSlot::DeclarationSpread(FrozenCodeKind::Stmts)
            }
            Some(parent) if syntax_hole.is_spread() && declaration_list_kind(parent).is_some() => {
                HoleSlot::DeclarationSpread(declaration_list_kind(parent).unwrap())
            }
            Some(
                parser::SyntaxKind::QuoteItemList
                | parser::SyntaxKind::ItemList
                | parser::SyntaxKind::ImplItemList
                | parser::SyntaxKind::TraitItemList,
            ) => HoleSlot::Items,
            Some(parser::SyntaxKind::RecordPatField)
                if kind == FrozenCodeKind::PatFields
                    && syntax_hole.syntax().ancestors().nth(3).as_ref() == Some(quote.syntax()) =>
            {
                HoleSlot::Name
            }
            Some(
                parser::SyntaxKind::FieldExpr
                | parser::SyntaxKind::RecordField
                | parser::SyntaxKind::RecordPatField
                | parser::SyntaxKind::FuncSignature
                | parser::SyntaxKind::TraitConstItem
                | parser::SyntaxKind::Const,
            ) => HoleSlot::Member,
            _ => HoleSlot::Name,
        },
        parser::SyntaxKind::QuoteHoleExpr if syntax_hole.is_spread() => HoleSlot::InitSpread,
        parser::SyntaxKind::QuoteHoleExpr => {
            let is_quote_body_stmt = syntax_hole
                .syntax()
                .parent()
                .and_then(|p| p.parent())
                .is_some_and(|gp| {
                    gp.kind() == parser::SyntaxKind::BlockExpr
                        && gp.parent().as_ref() == Some(quote.syntax())
                });
            let multi_entry_block = syntax_hole
                .syntax()
                .parent()
                .and_then(|p| p.parent())
                .and_then(ast::BlockExpr::cast)
                .is_some_and(|b| b.stmts().nth(1).is_some() || b.items().next().is_some());
            if is_quote_body_stmt
                && matches!(
                    kind,
                    FrozenCodeKind::Item | FrozenCodeKind::Arm | FrozenCodeKind::Where
                )
            {
                HoleSlot::Whole(kind)
            } else if kind == FrozenCodeKind::Pat {
                HoleSlot::PatExpr
            } else {
                HoleSlot::Expr { multi_entry_block }
            }
        }
        _ => return Err("unsupported quotation hole syntax"),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HoleClass {
    Scalar,
    Code(common::generation::FrozenCodeKind),
    Type,
    Field,
    Variant,
    Ident,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Admit {
    Yes,
    No(&'static str),
    Pending,
    Blocked,
}

impl HoleSlot {
    fn refusal(self, class: HoleClass) -> &'static str {
        use common::generation::FrozenCodeKind;
        if matches!(self, HoleSlot::Expr { .. }) && class == HoleClass::Field {
            return "a reflected field needs a projection, a record label, or `field_binding`";
        }
        match self {
            HoleSlot::Type { allows_name: false } => {
                "type quotation hole requires a `core::meta::Type` splice or a `Code<Ty>` splice"
            }
            HoleSlot::Type { allows_name: true } => {
                "type quotation hole requires a `core::meta::Type` splice or a `Code<Ty>` splice or a `core::meta::Ident` name"
            }
            HoleSlot::Name => "name quotation hole requires a `core::meta::Ident` splice",
            HoleSlot::TySpread => "type list splice requires a `Code<TyList>` splice",
            HoleSlot::InitSpread => "expression list splice requires a `Code<Init>` splice",
            HoleSlot::DeclarationSpread(FrozenCodeKind::Params) => {
                "parameter list splice requires a `Code<Params>` splice"
            }
            HoleSlot::DeclarationSpread(FrozenCodeKind::PatFields) => {
                "record pattern field list splice requires a `Code<PatFields>` splice"
            }
            HoleSlot::DeclarationSpread(FrozenCodeKind::Fields) => {
                "field list splice requires a `Code<Fields>` splice"
            }
            HoleSlot::DeclarationSpread(FrozenCodeKind::Variants) => {
                "variant list splice requires a `Code<Variants>` splice"
            }
            HoleSlot::DeclarationSpread(FrozenCodeKind::MsgVariants) => {
                "message variant list splice requires a `Code<MsgVariants>` splice"
            }
            HoleSlot::DeclarationSpread(FrozenCodeKind::Stmts) => {
                "statement list splice requires a `Code<Stmts>` splice"
            }
            HoleSlot::DeclarationSpread(FrozenCodeKind::RecvArms) => {
                "receiver arm list splice requires a `Code<RecvArms>` splice"
            }
            HoleSlot::DeclarationSpread(FrozenCodeKind::Uses) => {
                "requirement list splice requires a `Code<Uses>` splice"
            }
            HoleSlot::DeclarationSpread(_) => unreachable!("expected a declaration list kind"),
            HoleSlot::Pat | HoleSlot::PatExpr => {
                "pattern quotation hole requires `Code<Pat>` or scalar splice"
            }
            HoleSlot::Arm | HoleSlot::Whole(FrozenCodeKind::Arm) => {
                "match-arm quotation hole requires `Code<Arm>` splice"
            }
            HoleSlot::Where | HoleSlot::Whole(FrozenCodeKind::Where) => {
                "where-clause quotation hole requires `Code<Where>` splice"
            }
            HoleSlot::Items | HoleSlot::Whole(_) => {
                "item quotation hole requires `Code<Item>` splice"
            }
            HoleSlot::Member => {
                "field or member quotation hole requires a `core::meta::Field` or `core::meta::Ident` splice"
            }
            HoleSlot::Expr { .. } => {
                "expression quotation hole requires `Code<Expr>` or a Boolean or integer splice"
            }
        }
    }

    fn admits(self, class: HoleClass) -> bool {
        use common::generation::FrozenCodeKind;
        match self {
            HoleSlot::Type { allows_name } => {
                matches!(class, HoleClass::Type | HoleClass::Code(FrozenCodeKind::Ty))
                    || (allows_name && class == HoleClass::Ident)
            }
            HoleSlot::Name => class == HoleClass::Ident,
            HoleSlot::TySpread => class == HoleClass::Code(FrozenCodeKind::TyList),
            HoleSlot::InitSpread => class == HoleClass::Code(FrozenCodeKind::Init),
            HoleSlot::DeclarationSpread(kind) => class == HoleClass::Code(kind),
            HoleSlot::Pat | HoleSlot::PatExpr => {
                matches!(
                    class,
                    HoleClass::Scalar | HoleClass::Code(FrozenCodeKind::Pat)
                )
            }
            HoleSlot::Arm => class == HoleClass::Code(FrozenCodeKind::Arm),
            HoleSlot::Where => class == HoleClass::Code(FrozenCodeKind::Where),
            HoleSlot::Items => class == HoleClass::Code(FrozenCodeKind::Item),
            HoleSlot::Member => matches!(class, HoleClass::Field | HoleClass::Ident),
            HoleSlot::Whole(kind) => class == HoleClass::Code(kind),
            HoleSlot::Expr { multi_entry_block } => {
                matches!(
                    class,
                    HoleClass::Scalar | HoleClass::Ident | HoleClass::Code(FrozenCodeKind::Expr)
                ) || multi_entry_block && class == HoleClass::Code(FrozenCodeKind::Item)
            }
        }
    }

    pub(crate) fn admits_value<'db>(self, value: &SemConstValue<'db>) -> Result<(), &'static str> {
        let class = match value {
            SemConstValue::Scalar {
                value: SemConstScalar::Bool(_) | SemConstScalar::Int { .. },
                ..
            } => HoleClass::Scalar,
            SemConstValue::ItemCode { code, .. } => HoleClass::Code(code.kind()),
            SemConstValue::Meta { value, .. } => match value {
                MetaValue::Type(_) => HoleClass::Type,
                MetaValue::Field(_) => HoleClass::Field,
                MetaValue::Variant(_) => HoleClass::Variant,
                MetaValue::Ident(_) => HoleClass::Ident,
            },
            _ => HoleClass::Unsupported,
        };
        self.admit_class(class)
    }

    pub(crate) fn admits_ty<'db>(self, db: &'db dyn HirAnalysisDb, ty: TyId<'db>) -> Admit {
        if ty.has_invalid(db) {
            return Admit::Blocked;
        }
        match hole_class_of_ty(db, ty) {
            Some(class) => match self.admit_class(class) {
                Ok(()) => Admit::Yes,
                Err(reason) => Admit::No(reason),
            },
            None => Admit::Pending,
        }
    }

    fn admit_class(self, class: HoleClass) -> Result<(), &'static str> {
        if self.admits(class) {
            Ok(())
        } else {
            Err(self.refusal(class))
        }
    }
}

/// Whether the head can still become a different type. A known nominal
/// wrapper does not become a splice carrier when its arguments are filled.
fn has_unsettled_hole_head(db: &dyn HirAnalysisDb, ty: TyId<'_>) -> bool {
    matches!(
        ty.base_ty(db).data(db),
        TyData::TyVar(_)
            | TyData::TyParam(_)
            | TyData::AssocTy(_)
            | TyData::QualifiedTy(_)
            | TyData::TyBase(TyBase::Shape(ShapeCon::Value))
    )
}

fn hole_class_of_ty<'db>(db: &'db dyn HirAnalysisDb, ty: TyId<'db>) -> Option<HoleClass> {
    if let Some(kind) = code_kind_from_ty(db, ty) {
        return Some(HoleClass::Code(kind));
    }
    let ty = ty.as_view(db).unwrap_or(ty);
    if ty.is_integral(db) || ty.is_bool(db) {
        return Some(HoleClass::Scalar);
    }
    if ty.is_never(db) || has_unsettled_hole_head(db, ty) {
        return None;
    }
    let (base, args) = ty.decompose_ty_app(db);
    let TyData::TyBase(TyBase::Adt(adt)) = base.data(db) else {
        return Some(HoleClass::Unsupported);
    };
    let scope = adt.scope(db);
    let is = |path| resolve_lib_type_path(db, scope, path) == Some(base);
    if is("core::meta::Type") {
        Some(HoleClass::Type)
    } else if is("core::meta::Field") {
        Some(HoleClass::Field)
    } else if is("core::meta::Variant") {
        Some(HoleClass::Variant)
    } else if is("core::meta::Ident") {
        Some(HoleClass::Ident)
    } else if is("core::meta::Code")
        && args
            .first()
            .is_some_and(|arg| has_unsettled_hole_head(db, *arg))
    {
        None
    } else {
        Some(HoleClass::Unsupported)
    }
}

pub(crate) fn quote_is_all_hole_stmts(quote: &ast::QuoteExpr) -> bool {
    let Some(block) = quote.body() else {
        return false;
    };
    let mut stmts = block.stmts().peekable();
    stmts.peek().is_some()
        && block.items().next().is_none()
        && stmts.all(|stmt| {
            matches!(
                stmt.kind(),
                ast::StmtKind::Expr(expr)
                    if expr
                        .expr()
                        .is_some_and(|e| matches!(e.kind(), ast::ExprKind::QuoteHole(_)))
            )
        })
}

fn declaration_list_kind(kind: parser::SyntaxKind) -> Option<common::generation::FrozenCodeKind> {
    use common::generation::FrozenCodeKind;
    Some(match kind {
        parser::SyntaxKind::FuncParamList => FrozenCodeKind::Params,
        parser::SyntaxKind::RecordFieldDefList
        | parser::SyntaxKind::ContractFields
        | parser::SyntaxKind::MsgVariantParams => FrozenCodeKind::Fields,
        parser::SyntaxKind::RecordPatFieldList => FrozenCodeKind::PatFields,
        parser::SyntaxKind::VariantDefList => FrozenCodeKind::Variants,
        parser::SyntaxKind::MsgVariantList => FrozenCodeKind::MsgVariants,
        parser::SyntaxKind::RecvArmList => FrozenCodeKind::RecvArms,
        parser::SyntaxKind::UsesParamList => FrozenCodeKind::Uses,
        parser::SyntaxKind::QuoteStmtList => FrozenCodeKind::Stmts,
        _ => return None,
    })
}

pub(super) fn quote_declaration_list(quote: &ast::QuoteExpr) -> Option<parser::SyntaxNode> {
    quote
        .syntax()
        .children()
        .find(|node| declaration_list_kind(node.kind()).is_some())
}

pub(crate) fn quote_syntax_kinds(
    quote: &ast::QuoteExpr,
) -> Vec<common::generation::FrozenCodeKind> {
    use common::generation::FrozenCodeKind;
    if quote.pattern().is_some() {
        return vec![FrozenCodeKind::Pat];
    }
    if quote.item_list().is_some() {
        return vec![FrozenCodeKind::Item];
    }
    if quote.where_clause().is_some() {
        return vec![FrozenCodeKind::Where];
    }
    if quote.arm_list().is_some() {
        return vec![FrozenCodeKind::Arm];
    }
    if let Some(kind) =
        quote_declaration_list(quote).and_then(|list| declaration_list_kind(list.kind()))
    {
        return vec![kind];
    }
    if quote.is_type_quote() {
        // One plain type is a type or a one-element list, settled by the
        // expected type; anything else is a list.
        let one_plain_type = quote.type_list().is_some_and(|list| {
            let mut types = list.into_iter();
            matches!(
                (types.next(), types.next()),
                (Some(first), None)
                    if !matches!(first.kind(), ast::TypeKind::QuoteHole(hole) if hole.is_spread())
            )
        });
        return if one_plain_type {
            vec![FrozenCodeKind::Ty, FrozenCodeKind::TyList]
        } else {
            vec![FrozenCodeKind::TyList]
        };
    }
    let Some(block) = quote.body() else {
        return vec![];
    };
    if quote_is_all_hole_stmts(quote) {
        return vec![
            FrozenCodeKind::Item,
            FrozenCodeKind::Expr,
            FrozenCodeKind::Pat,
            FrozenCodeKind::Arm,
            FrozenCodeKind::Where,
        ];
    }
    let stmts = block.stmts().count();
    let items = block.items().next().is_some();
    match (stmts, items) {
        (0, false) => vec![FrozenCodeKind::Expr, FrozenCodeKind::Item],
        (0, true) => vec![FrozenCodeKind::Item, FrozenCodeKind::Expr],
        (1, false) => vec![FrozenCodeKind::Expr, FrozenCodeKind::Pat],
        _ => vec![FrozenCodeKind::Expr],
    }
}

/// One source walk shared by producer lowering, construction, and output copying.
pub(crate) fn quote_holes(quote: &ast::QuoteExpr) -> Result<Vec<QuoteHoleNode>, &'static str> {
    let mut holes = Vec::new();
    for node in quote.syntax().descendants() {
        if ast::QuoteExpr::can_cast(node.kind()) && node != *quote.syntax() {
            return Err("nested quote expressions are not supported");
        }
        if QuoteHoleNode::is_hole_kind(node.kind()) {
            if node
                .ancestors()
                .skip(1)
                .take_while(|ancestor| ancestor != quote.syntax())
                .any(|ancestor| QuoteHoleNode::is_hole_kind(ancestor.kind()))
            {
                return Err("nested quotation holes are not supported");
            }
            holes.push(QuoteHoleNode { node });
        }
    }
    Ok(holes)
}

/// The single statement of which kinds of type fragment are admitted today.
///
/// Only `*` is admitted. A kind known only where the fragment is spliced (the
/// destination's `Self` or one of its associated types) is admitted here and
/// judged there. This function is the only limit on the kind of a fragment:
/// a placeholder is open where a quotation is written, the kind each position
/// expects is recorded by the hole mapping (`type_hole_map`), and a value is
/// held to that position by the ordinary application rule, never to `*`.
/// Widening to constructors changes this function and nothing else.
pub fn fragment_kind_admitted(kind: &common::generation::FrozenTyKind) -> bool {
    use common::generation::FrozenTyKind;
    #[cfg(test)]
    {
        if relaxation::admits(kind) {
            return true;
        }
    }
    matches!(kind, FrozenTyKind::Star | FrozenTyKind::Destination)
}

/// A test-only control that relaxes the one function above: while it is on,
/// the constructor `* -> *` is admitted too. It is a thread-local switch, so
/// a test turns it on for its own run only, and nothing outside this crate's
/// unit tests can see it.
#[cfg(test)]
pub(crate) mod relaxation {
    use common::generation::FrozenTyKind;
    use std::cell::Cell;

    thread_local! {
        static ADMIT_CONSTRUCTORS: Cell<bool> = const { Cell::new(false) };
    }

    /// Admits `* -> *` for as long as the returned guard lives.
    pub(crate) fn admit_constructors() -> Guard {
        ADMIT_CONSTRUCTORS.with(|on| on.set(true));
        Guard
    }

    pub(crate) struct Guard;

    impl Drop for Guard {
        fn drop(&mut self) {
            ADMIT_CONSTRUCTORS.with(|on| on.set(false));
        }
    }

    pub(super) fn admits(kind: &FrozenTyKind) -> bool {
        ADMIT_CONSTRUCTORS.with(Cell::get)
            && matches!(
                kind,
                FrozenTyKind::Arrow(param, result)
                    if **param == FrozenTyKind::Star && **result == FrozenTyKind::Star
            )
    }
}

/// The refusal for an `append` whose result would hold more occurrences than a
/// `usize` can count. The evaluator's step charge normally ends such a
/// computation first.
const LIST_TOO_LONG: &str = "append would produce a list with more elements than can be counted";

/// Why `ItemCode::append` or `ItemCode::push_init` produced no value: the
/// operands were refused, or the step meter that pays for the result refused
/// the charge (the step limit would be passed; the counter is unchanged).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppendError {
    Invalid(&'static str),
    BudgetExceeded,
}

/// The refusal for a kind that `fragment_kind_admitted` does not admit.
pub(crate) const FRAGMENT_KIND_NOT_ADMITTED: &str =
    "a type fragment of this kind is not admitted yet: only kind `*`";

/// A type splice enters a quotation with its kind: a handle with the kind of
/// the type it was issued for, a fragment or list with the kinds it carries.
/// Each must be admitted by `fragment_kind_admitted`.
fn hole_kinds_admitted<'db>(
    db: &'db dyn HirAnalysisDb,
    value: &SemConstValue<'db>,
) -> Result<(), &'static str> {
    let kinds = match value {
        SemConstValue::Meta {
            value: MetaValue::Type(handle),
            ..
        } => vec![freeze_kind(handle.ty().kind(db))],
        SemConstValue::ItemCode { code, .. } => code.distinct_elem_kinds(),
        _ => Vec::new(),
    };
    if kinds.iter().all(fragment_kind_admitted) {
        Ok(())
    } else {
        Err(FRAGMENT_KIND_NOT_ADMITTED)
    }
}

/// The carried form of a compiler kind.
pub fn freeze_kind(
    kind: &crate::analysis::ty::ty_def::Kind<'_>,
) -> common::generation::FrozenTyKind {
    use crate::analysis::ty::ty_def::Kind;
    use common::generation::FrozenTyKind;
    match kind {
        Kind::Star => FrozenTyKind::Star,
        Kind::Abs(arrow) => FrozenTyKind::Arrow(
            Box::new(freeze_kind(&arrow.0)),
            Box::new(freeze_kind(&arrow.1)),
        ),
        Kind::Constraint | Kind::ConstAbs(_) | Kind::Any | Kind::Shape | Kind::Const => {
            FrozenTyKind::Other
        }
    }
}

/// Whether a type written in a quotation starts with `Self`, which names the
/// destination and so has the destination's kind.
pub(crate) fn names_destination(ty: &ast::Type) -> bool {
    let ast::TypeKind::Path(path) = ty.kind() else {
        return false;
    };
    path.path()
        .and_then(|path| path.segments().next())
        .is_some_and(|segment| matches!(segment.kind(), Some(ast::PathSegmentKind::SelfTy(_))))
}

/// The kind `fragment_kind_admitted` admits, as a compiler kind: what a type
/// fragment is held to where it is written (the expected kind in a refusal).
pub fn admitted_fragment_kind<'db>() -> crate::analysis::ty::ty_def::Kind<'db> {
    crate::analysis::ty::ty_def::Kind::Star
}

/// The compiler kind of a carried kind: what a placeholder takes where the value
/// that fills it is known. `Destination` is decided where the fragment is
/// spliced and so constrains nothing before that.
pub fn thaw_kind<'db>(
    kind: &common::generation::FrozenTyKind,
) -> crate::analysis::ty::ty_def::Kind<'db> {
    use crate::analysis::ty::ty_def::Kind;
    use common::generation::FrozenTyKind;
    match kind {
        FrozenTyKind::Star => Kind::Star,
        FrozenTyKind::Arrow(param, result) => {
            Kind::Abs(Box::new((thaw_kind(param), thaw_kind(result))))
        }
        FrozenTyKind::Destination | FrozenTyKind::Other => Kind::Any,
    }
}

/// The kind of what is left of a constructor of kind `head` after it is applied
/// to `args` arguments, or `None` when it takes fewer.
fn kind_after<'db>(
    head: &crate::analysis::ty::ty_def::Kind<'db>,
    args: usize,
) -> Option<crate::analysis::ty::ty_def::Kind<'db>> {
    use crate::analysis::ty::ty_def::Kind;
    let mut kind = head.clone();
    for _ in 0..args {
        kind = match kind {
            Kind::Abs(arrow) => {
                let (_, rest) = *arrow;
                rest
            }
            Kind::ConstAbs(arrow) => {
                let (_, rest) = *arrow;
                rest
            }
            Kind::Any => Kind::Any,
            _ => return None,
        };
    }
    Some(kind)
}

/// The kind a constructor of kind `head` takes for its argument at `position`
/// (counting from 0), by the ordinary application rule, or `None` when it takes
/// fewer arguments.
fn param_kind<'db>(
    head: &crate::analysis::ty::ty_def::Kind<'db>,
    position: usize,
) -> Option<crate::analysis::ty::ty_def::Kind<'db>> {
    use crate::analysis::ty::ty_def::Kind;
    match kind_after(head, position)? {
        Kind::Abs(arrow) => {
            let (param, _) = *arrow;
            Some(param)
        }
        Kind::ConstAbs(_) => Some(Kind::Const),
        Kind::Any => Some(Kind::Any),
        _ => None,
    }
}

/// What the position of a type hole expects of the kinds the hole is given.
/// It is recorded where the quotation is written, from the types written
/// around the hole, and held to the hole's operand where the operand is known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HolePosition<'db> {
    /// The hole's index among the holes of the quotation, in source order.
    pub(crate) hole: u16,
    /// Whether the hole is a list splice `${..xs}`, which stands for many types.
    pub(crate) list: bool,
    pub(crate) expected: Expected<'db>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Expected<'db> {
    /// An element of a tuple type: every type the hole stands for has this kind.
    Each(crate::analysis::ty::ty_def::Kind<'db>),
    /// An argument of an application of a constructor of kind `head` (the kind
    /// of the constructor before any argument). `index` arguments written in
    /// the list stand before the hole. Each list splice in `lists` (hole indices,
    /// in order) stands before it too and moves it by as many places as the list
    /// has types, which is known only where the list is: until then the kind the
    /// position expects is deferred.
    Argument {
        head: crate::analysis::ty::ty_def::Kind<'db>,
        index: usize,
        lists: Vec<u16>,
    },
}

impl<'db> Expected<'db> {
    /// The hole indices of the list splices that move this position.
    fn lists(&self) -> &[u16] {
        match self {
            Expected::Each(_) => &[],
            Expected::Argument { lists, .. } => lists,
        }
    }

    /// The kind the position expects of the type `offset` places into what the
    /// hole stands for, given the length of every list before it. `None` when
    /// the constructor takes fewer arguments than that place.
    fn kind_at(
        &self,
        offset: usize,
        len_of: &dyn Fn(u16) -> usize,
    ) -> Option<crate::analysis::ty::ty_def::Kind<'db>> {
        match self {
            Expected::Each(kind) => Some(kind.clone()),
            Expected::Argument { head, index, lists } => {
                let before: usize = lists.iter().map(|hole| len_of(*hole)).sum();
                param_kind(head, index + before + offset)
            }
        }
    }
}

/// The hole mapping of a type quotation: for every hole inside a written type,
/// the kind its position expects, as the ordinary application rule gives it. A
/// position after a list splice is recorded as depending on that list. A hole
/// that is a whole element of the quotation has no position, and a hole whose
/// position is not in the argument list of a written constructor (a trait's
/// arguments, a `Self`-rooted type) is judged where the fragment is spliced.
pub(crate) fn type_hole_map<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    written: &[Option<crate::hir_def::TypeId<'db>>],
) -> Vec<HolePosition<'db>> {
    let mut map = Vec::new();
    for ty in written.iter().flatten() {
        collect_hole_positions(db, scope, *ty, &mut map);
    }
    map
}

/// The splice a generic argument is, if it is one.
fn argument_splice<'db>(
    db: &'db dyn HirAnalysisDb,
    arg: &crate::hir_def::GenericArg<'db>,
) -> Option<u16> {
    use crate::hir_def::{GenericArg, QuotePlaceholderRole, TypeKind};
    let GenericArg::Type(arg) = arg else {
        return None;
    };
    match arg.ty.to_opt()?.data(db) {
        TypeKind::QuotePlaceholder(_, QuotePlaceholderRole::Splice { hole }) => Some(*hole),
        _ => None,
    }
}

/// The kind of the constructor a path names, before any argument is applied:
/// the path with the arguments of its last segment taken off, as a type
/// argument is lowered, so that a constructor keeps its own kind. `None` when
/// the path does not name a type constructor that can be told apart this way.
fn path_head_kind<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    path: crate::hir_def::PathId<'db>,
) -> Option<crate::analysis::ty::ty_def::Kind<'db>> {
    use crate::hir_def::{GenericArgListId, Partial, TypeId, TypeKind};
    let bare = path.with_generic_args(db, GenericArgListId::none(db))?;
    let head = written_ty(
        db,
        scope,
        TypeId::new(db, TypeKind::Path(Partial::Present(bare))),
    );
    (!head.has_invalid(db)).then(|| head.kind(db).clone())
}

fn collect_hole_positions<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    ty: crate::hir_def::TypeId<'db>,
    map: &mut Vec<HolePosition<'db>>,
) {
    use crate::analysis::ty::ty_def::Kind;
    use crate::hir_def::{GenericArg, PathKind, QuotePlaceholderRole as Role, TypeKind};
    match ty.data(db) {
        TypeKind::Mode(_, inner) | TypeKind::Ptr(inner) | TypeKind::Array(inner, _) => {
            if let Some(inner) = inner.to_opt() {
                collect_hole_positions(db, scope, inner, map);
            }
        }
        TypeKind::Tuple(elems) => {
            for elem in elems.data(db) {
                let Some(elem) = elem.to_opt() else {
                    continue;
                };
                match elem.data(db) {
                    TypeKind::QuotePlaceholder(_, Role::Splice { hole }) => {
                        map.push(HolePosition {
                            hole: *hole,
                            list: false,
                            expected: Expected::Each(Kind::Star),
                        })
                    }
                    TypeKind::QuotePlaceholder(_, Role::Spread { hole }) => {
                        map.push(HolePosition {
                            hole: *hole,
                            list: true,
                            expected: Expected::Each(Kind::Star),
                        })
                    }
                    _ => collect_hole_positions(db, scope, elem, map),
                }
            }
        }
        TypeKind::Path(path) => {
            let Some(path) = path.to_opt() else {
                return;
            };
            let segments = path.len(db);
            for idx in 0..segments {
                let Some(segment) = path.segment(db, idx) else {
                    continue;
                };
                if let PathKind::QualifiedType { type_, .. } = segment.kind(db) {
                    collect_hole_positions(db, scope, type_, map);
                }
                let args = segment.generic_args(db);
                let lists = args.lists(db);
                let holes_here = !lists.is_empty()
                    || args
                        .data(db)
                        .iter()
                        .any(|arg| argument_splice(db, arg).is_some());
                // Only the arguments of the last segment are applied to the
                // constructor the path names.
                let head = if idx + 1 == segments && holes_here {
                    path_head_kind(db, scope, path)
                } else {
                    None
                };
                for (i, arg) in args.data(db).iter().enumerate() {
                    if let Some(hole) = argument_splice(db, arg) {
                        if let Some(head) = &head {
                            map.push(HolePosition {
                                hole,
                                list: false,
                                expected: Expected::Argument {
                                    head: head.clone(),
                                    index: i,
                                    lists: lists
                                        .iter()
                                        .filter(|(after, _)| usize::from(*after) <= i)
                                        .map(|(_, list)| *list)
                                        .collect(),
                                },
                            });
                        }
                        continue;
                    }
                    let nested = match arg {
                        GenericArg::Type(arg) => arg.ty.to_opt(),
                        GenericArg::AssocType(arg) => arg.ty.to_opt(),
                        GenericArg::Const(_) | GenericArg::Mode(_) | GenericArg::Infer => None,
                    };
                    if let Some(nested) = nested {
                        collect_hole_positions(db, scope, nested, map);
                    }
                }
                if let Some(head) = &head {
                    for (k, (after, hole)) in lists.iter().enumerate() {
                        map.push(HolePosition {
                            hole: *hole,
                            list: true,
                            expected: Expected::Argument {
                                head: head.clone(),
                                index: usize::from(*after),
                                lists: lists[..k].iter().map(|(_, list)| *list).collect(),
                            },
                        });
                    }
                }
            }
        }
        TypeKind::AuthoredField(_)
        | TypeKind::Primitive(..)
        | TypeKind::Never
        | TypeKind::TraitFamily(_)
        | TypeKind::QuotePlaceholder(..) => {}
    }
}

/// A refusal of the types of a quotation, with the operand it belongs to when
/// there is one.
#[derive(Debug)]
pub(crate) struct ElemKindRefusal {
    pub(crate) operand: Option<crate::hir_def::ExprId>,
    pub(crate) message: String,
}

impl From<&'static str> for ElemKindRefusal {
    fn from(message: &'static str) -> Self {
        Self {
            operand: None,
            message: message.to_string(),
        }
    }
}

impl From<String> for ElemKindRefusal {
    fn from(message: String) -> Self {
        Self {
            operand: None,
            message,
        }
    }
}

/// The kinds a type hole is given by its operand, in order: a handle gives its
/// type's kind, a fragment its one carried kind, and a list the kinds it carries.
fn supplied_kinds<'db>(
    db: &'db dyn HirAnalysisDb,
    value: &SemConstValue<'db>,
    list: bool,
) -> Option<Vec<common::generation::FrozenTyKind>> {
    match value {
        SemConstValue::ItemCode { code, .. } if list => Some(code.elem_kinds()),
        SemConstValue::ItemCode { code, .. } => {
            Some(code.elem_kinds().into_iter().take(1).collect())
        }
        SemConstValue::Meta {
            value: MetaValue::Type(handle),
            ..
        } if !list => Some(vec![freeze_kind(handle.ty().kind(db))]),
        _ => None,
    }
}

/// The kind of a type written in a quotation, lowered where it was written, as
/// a type argument is, so that a constructor keeps its own kind.
pub(crate) fn written_type_kind<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    ty: crate::hir_def::TypeId<'db>,
) -> common::generation::FrozenTyKind {
    freeze_kind(written_ty(db, scope, ty).kind(db))
}

/// The type parameters of the writer's own scope (the function or
/// implementation a quotation is written in) that a written type names, in
/// order of first occurrence. A splice and a `Self`-rooted path are
/// placeholders and name none.
pub(crate) fn writer_type_params<'db>(
    db: &'db dyn HirAnalysisDb,
    ty: TyId<'db>,
) -> Vec<TyParam<'db>> {
    struct Collector<'db> {
        db: &'db dyn HirAnalysisDb,
        params: Vec<TyParam<'db>>,
    }
    impl<'db> TyVisitor<'db> for Collector<'db> {
        fn db(&self) -> &'db dyn HirAnalysisDb {
            self.db
        }

        fn visit_param(&mut self, param: &TyParam<'db>) {
            if param.is_normal() && !self.params.contains(param) {
                self.params.push(param.clone());
            }
        }
    }
    let mut collector = Collector {
        db,
        params: Vec::new(),
    };
    ty.visit_with(&mut collector);
    collector.params
}

/// A type written in a quotation, lowered where it was written as a type
/// argument is (so a constructor keeps its own kind).
pub(crate) fn written_ty<'db>(
    db: &'db dyn HirAnalysisDb,
    scope: ScopeId<'db>,
    ty: crate::hir_def::TypeId<'db>,
) -> TyId<'db> {
    use crate::analysis::{
        name_resolution::TypePosition,
        ty::{const_ty::ConstBodyLowering, trait_resolution::PredicateListId},
    };
    let (lowered, ..) = crate::analysis::ty::ty_lower::lower_hir_ty_with_resolutions(
        db,
        ty,
        scope,
        PredicateListId::empty_list(db),
        TypePosition::GenericArg,
        ConstBodyLowering::Eager,
    );
    lowered
}

pub fn code_kind_from_ty<'db>(
    db: &'db dyn HirAnalysisDb,
    ty: TyId<'db>,
) -> Option<common::generation::FrozenCodeKind> {
    use common::generation::FrozenCodeKind;
    let ty = ty.as_view(db).unwrap_or(ty);
    let (base, args) = ty.decompose_ty_app(db);
    let TyData::TyBase(TyBase::Adt(adt)) = base.data(db) else {
        return None;
    };
    let scope = adt.scope(db);
    if resolve_lib_type_path(db, scope, "core::meta::Code") != Some(base) || args.len() != 1 {
        return None;
    }
    let marker = args[0].as_view(db).unwrap_or(args[0]);
    for (path, kind) in [
        ("core::meta::Item", FrozenCodeKind::Item),
        ("core::meta::Expr", FrozenCodeKind::Expr),
        ("core::meta::Pat", FrozenCodeKind::Pat),
        ("core::meta::Arm", FrozenCodeKind::Arm),
        ("core::meta::Where", FrozenCodeKind::Where),
        ("core::meta::Init", FrozenCodeKind::Init),
        ("core::meta::Ty", FrozenCodeKind::Ty),
        ("core::meta::TyList", FrozenCodeKind::TyList),
        ("core::meta::Params", FrozenCodeKind::Params),
        ("core::meta::Fields", FrozenCodeKind::Fields),
        ("core::meta::PatFields", FrozenCodeKind::PatFields),
        ("core::meta::Variants", FrozenCodeKind::Variants),
        ("core::meta::MsgVariants", FrozenCodeKind::MsgVariants),
        ("core::meta::RecvArms", FrozenCodeKind::RecvArms),
        ("core::meta::Uses", FrozenCodeKind::Uses),
        ("core::meta::Stmts", FrozenCodeKind::Stmts),
    ] {
        if resolve_lib_type_path(db, scope, path) == Some(marker) {
            return Some(kind);
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, SalsaValue)]
pub enum CodeData<'db> {
    StringLiteral(StringId<'db>),
    BindScoped {
        binder: ScopedBindingKind,
        token: usize,
        body: Box<ItemCode<'db>>,
    },
    ScopedBinding {
        binder: ScopedBindingKind,
        token: usize,
        label: IdentHandle<'db>,
        declaration: bool,
    },
    Template {
        kind: common::generation::FrozenCodeKind,
        key: crate::analysis::semantic::SemanticInstanceKey<'db>,
        expression: crate::hir_def::ExprId,
        holes: Box<[SemConstId<'db>]>,
        /// The kind of each element of a type quotation, after expanding spreads.
        elem_kinds: Box<[common::generation::FrozenTyKind]>,
    },
    Empty {
        kind: common::generation::FrozenCodeKind,
    },
    /// The initializers of a `Code<Init>` list, one `Code<Expr>` per occurrence.
    InitList(PersistentList<ItemCode<'db>>),
    /// A concatenation of list fragments of one kind (`Item`, `Arm`, `Where`,
    /// `TyList`), built by `append`. `parts` holds one non-empty template per
    /// occurrence, in order. Appending shares the operands' storage, so a
    /// fragment that is appended to itself repeatedly is counted, not copied.
    Concat {
        kind: common::generation::FrozenCodeKind,
        parts: PersistentList<ItemCode<'db>>,
    },
    ConstructType {
        ty: TypeHandle<'db>,
        inits: Box<[ItemCode<'db>]>,
    },
    ConstructVariant {
        variant: VariantHandle<'db>,
        inits: Box<[ItemCode<'db>]>,
    },
    TypePat {
        ty: TypeHandle<'db>,
        slot: usize,
    },
    VariantPat {
        variant: VariantHandle<'db>,
        slot: usize,
    },
    FieldBinding {
        field: FieldHandle<'db>,
        slot: usize,
    },
}

/// A checked compile-time syntax fragment carrying its category, lexical origin,
/// evaluated splice values, and expanded node count for step-budget charging.
#[derive(Clone, Debug, PartialEq, Eq, Hash, SalsaValue)]
pub struct ItemCode<'db> {
    data: CodeData<'db>,
    expanded_nodes: usize,
    contains_scoped_bindings: bool,
}

impl<'db> ItemCode<'db> {
    pub(crate) fn string_literal(db: &'db dyn HirAnalysisDb, text: String) -> Self {
        // Each expanded occurrence carries the text as well as the literal node.
        let expanded_nodes = text.len().saturating_add(1);
        Self {
            data: CodeData::StringLiteral(StringId::new(db, text)),
            expanded_nodes,
            contains_scoped_bindings: false,
        }
    }

    pub fn empty(kind: common::generation::FrozenCodeKind) -> Self {
        Self {
            data: CodeData::Empty { kind },
            expanded_nodes: 0,
            contains_scoped_bindings: false,
        }
    }

    pub fn data(&self) -> &CodeData<'db> {
        &self.data
    }

    pub fn kind(&self) -> common::generation::FrozenCodeKind {
        use common::generation::FrozenCodeKind;
        match &self.data {
            CodeData::Template { kind, .. }
            | CodeData::Empty { kind }
            | CodeData::Concat { kind, .. } => *kind,
            CodeData::BindScoped { body, .. } => body.kind(),
            CodeData::ScopedBinding {
                declaration: true, ..
            } => FrozenCodeKind::Pat,
            CodeData::ScopedBinding {
                declaration: false, ..
            } => FrozenCodeKind::Expr,
            CodeData::InitList(_) => FrozenCodeKind::Init,
            CodeData::StringLiteral(_)
            | CodeData::ConstructType { .. }
            | CodeData::ConstructVariant { .. }
            | CodeData::FieldBinding { .. } => FrozenCodeKind::Expr,
            CodeData::TypePat { .. } | CodeData::VariantPat { .. } => FrozenCodeKind::Pat,
        }
    }

    pub(crate) fn scoped_binding(
        binder: ScopedBindingKind,
        token: usize,
        label: IdentHandle<'db>,
        declaration: bool,
    ) -> Self {
        Self {
            data: CodeData::ScopedBinding {
                binder,
                token,
                label,
                declaration,
            },
            expanded_nodes: 1,
            contains_scoped_bindings: true,
        }
    }

    pub(crate) fn close_scoped_binding(
        self,
        db: &'db dyn HirAnalysisDb,
        binder: ScopedBindingKind,
        token: usize,
        active: &[usize],
    ) -> Result<Self, &'static str> {
        use common::generation::FrozenCodeKind;
        match (binder, self.kind()) {
            (ScopedBindingKind::Receiver, FrozenCodeKind::Item | FrozenCodeKind::RecvArms)
            | (ScopedBindingKind::Local, FrozenCodeKind::Stmts) => {}
            (ScopedBindingKind::Receiver, _) => {
                return Err("receiver binding callback must return Code<Item> or Code<RecvArms>");
            }
            (ScopedBindingKind::Local, _) => {
                return Err("local binding callback must return Code<Stmts>");
            }
        }
        let mut declarations = 0;
        self.visit_free_scoped_bindings(db, &mut |found, declaration| {
            if !active.contains(&found) {
                return Err("scoped binding escaped its callback");
            }
            declarations += usize::from(found == token && declaration);
            Ok(())
        })?;
        if declarations != 1 {
            return Err(match binder {
                ScopedBindingKind::Receiver => {
                    "callback must return exactly one declaring receiver pattern for its binding"
                }
                ScopedBindingKind::Local => {
                    "callback must return exactly one declaring local pattern for its binding"
                }
            });
        }
        let expanded_nodes = self.expanded_nodes.saturating_add(1);
        Ok(Self {
            data: CodeData::BindScoped {
                binder,
                token,
                body: Box::new(self),
            },
            expanded_nodes,
            contains_scoped_bindings: true,
        })
    }

    pub(crate) fn visit_free_scoped_bindings(
        &self,
        db: &'db dyn HirAnalysisDb,
        visit: &mut impl FnMut(usize, bool) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.visit_scoped_bindings(db, &mut Vec::new(), visit)
    }

    fn visit_scoped_bindings(
        &self,
        db: &'db dyn HirAnalysisDb,
        enclosing: &mut Vec<usize>,
        visit: &mut impl FnMut(usize, bool) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        match &self.data {
            CodeData::BindScoped { token, body, .. } => {
                enclosing.push(*token);
                let result = body.visit_scoped_bindings(db, enclosing, visit);
                enclosing.pop();
                result?;
            }
            CodeData::ScopedBinding {
                token, declaration, ..
            } if !enclosing.contains(token) => {
                visit(*token, *declaration)?;
            }
            CodeData::Template { holes, .. } => {
                for hole in holes.iter() {
                    if let SemConstValue::ItemCode { code, .. } = hole.value(db) {
                        code.visit_scoped_bindings(db, enclosing, visit)?;
                    }
                }
            }
            CodeData::InitList(items) | CodeData::Concat { parts: items, .. } => {
                for item in items.iter() {
                    item.visit_scoped_bindings(db, enclosing, visit)?;
                }
            }
            CodeData::ConstructType { inits, .. } | CodeData::ConstructVariant { inits, .. } => {
                for item in inits.iter() {
                    item.visit_scoped_bindings(db, enclosing, visit)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The templates of a list fragment, one per occurrence: nothing for an
    /// empty fragment, the parts of a concatenation, otherwise the fragment
    /// itself.
    fn list_parts(&self) -> PersistentList<Self> {
        match &self.data {
            CodeData::Empty { .. } => PersistentList::new(),
            CodeData::Concat { parts, .. } => parts.clone(),
            _ => PersistentList::singleton(self.clone()),
        }
    }

    /// The initializers of a `Code<Init>` fragment.
    fn init_elements(&self) -> Result<PersistentList<Self>, &'static str> {
        match &self.data {
            CodeData::Empty {
                kind: common::generation::FrozenCodeKind::Init,
            } => Ok(PersistentList::new()),
            CodeData::InitList(items) => Ok(items.clone()),
            _ => Err("expected a `Code<Init>` initializer list"),
        }
    }

    /// Concatenate two list fragments of one kind. Neither operand is copied:
    /// the result shares their storage, so one operation costs the same
    /// however long the operands are and however often a fragment is
    /// repeated. Empty operands vanish, so `append(empty, l) = l =
    /// append(l, empty)`, and the order of the parts is the order of the
    /// operands, which makes `append` associative. `Code<Init>` lists
    /// concatenate their initializers.
    ///
    /// The count of occurrences is checked. The charge for expanded nodes is
    /// unchanged: it is the expanded node count of the result (the sum of both
    /// operands plus one, saturating, or the lone part when only one part
    /// remains), and it is charged to `meter` before the result exists and
    /// before anything is expanded. The debit is what `PersistentList::concat`
    /// requires to share storage, so a list cannot be longer than the nodes
    /// that were charged for it: every part counts for at least one expanded
    /// node, so the result holds at most `expanded_nodes` occurrences.
    ///
    /// **This is the rule the cost of comparing code lists rests on.** If the
    /// charge is ever made sublinear in the number of occurrences, the
    /// comparison of `PersistentList` (see its module documentation) must be
    /// revisited in the same change.
    pub fn append(
        first: &Self,
        second: &Self,
        meter: &mut StepMeter<'_>,
    ) -> Result<Self, AppendError> {
        use common::generation::FrozenCodeKind;
        let kind = first.kind();
        if kind != second.kind() {
            return Err(AppendError::Invalid(
                "append requires two fragments of the same list kind",
            ));
        }
        if !matches!(
            kind,
            FrozenCodeKind::Item
                | FrozenCodeKind::Arm
                | FrozenCodeKind::Where
                | FrozenCodeKind::Init
                | FrozenCodeKind::TyList
                | FrozenCodeKind::Params
                | FrozenCodeKind::Fields
                | FrozenCodeKind::PatFields
                | FrozenCodeKind::Variants
                | FrozenCodeKind::MsgVariants
                | FrozenCodeKind::RecvArms
                | FrozenCodeKind::Uses
                | FrozenCodeKind::Stmts
        ) {
            return Err(AppendError::Invalid("append requires list fragments"));
        }
        let contains_scoped_bindings =
            first.contains_scoped_bindings || second.contains_scoped_bindings;
        let expanded_nodes = first
            .expanded_nodes
            .saturating_add(second.expanded_nodes)
            .saturating_add(1);
        if kind == FrozenCodeKind::Init {
            let (first_items, second_items) = (
                first.init_elements().map_err(AppendError::Invalid)?,
                second.init_elements().map_err(AppendError::Invalid)?,
            );
            first_items
                .len()
                .checked_add(second_items.len())
                .ok_or(AppendError::Invalid(LIST_TOO_LONG))?;
            let debit = meter
                .charge(expanded_nodes)
                .map_err(|_| AppendError::BudgetExceeded)?;
            let items = first_items
                .concat(&second_items, debit)
                .map_err(|_| AppendError::Invalid(LIST_TOO_LONG))?;
            return Ok(Self {
                data: CodeData::InitList(items),
                expanded_nodes,
                contains_scoped_bindings,
            });
        }
        let (first_parts, second_parts) = (first.list_parts(), second.list_parts());
        let total = first_parts
            .len()
            .checked_add(second_parts.len())
            .ok_or(AppendError::Invalid(LIST_TOO_LONG))?;
        match total {
            0 => {
                meter
                    .charge(expanded_nodes)
                    .map_err(|_| AppendError::BudgetExceeded)?;
                Ok(Self {
                    data: CodeData::Empty { kind },
                    expanded_nodes,
                    contains_scoped_bindings,
                })
            }
            1 => {
                let part = first_parts
                    .first()
                    .or_else(|| second_parts.first())
                    .expect("a list of one part has a first part")
                    .clone();
                meter
                    .charge(part.expanded_nodes)
                    .map_err(|_| AppendError::BudgetExceeded)?;
                Ok(part)
            }
            _ => {
                let debit = meter
                    .charge(expanded_nodes)
                    .map_err(|_| AppendError::BudgetExceeded)?;
                let parts = first_parts
                    .concat(&second_parts, debit)
                    .map_err(|_| AppendError::Invalid(LIST_TOO_LONG))?;
                Ok(Self {
                    data: CodeData::Concat { kind, parts },
                    expanded_nodes,
                    contains_scoped_bindings,
                })
            }
        }
    }

    /// Appends one initializer to a `Code<Init>` list. Charged as `append` is:
    /// the expanded node count of the result, the sum of the list, the
    /// initializer and one, is charged to `meter` before the result exists.
    pub fn push_init(
        list: &Self,
        expr: Self,
        meter: &mut StepMeter<'_>,
    ) -> Result<Self, AppendError> {
        use common::generation::FrozenCodeKind;
        if expr.kind() != FrozenCodeKind::Expr {
            return Err(AppendError::Invalid(
                "push_init requires a `Code<Expr>` initializer",
            ));
        }
        let existing = list
            .init_elements()
            .map_err(|_| AppendError::Invalid("push_init requires a `Code<Init>` list"))?;
        let expanded_nodes = list
            .expanded_nodes
            .saturating_add(expr.expanded_nodes)
            .saturating_add(1);
        existing
            .len()
            .checked_add(1)
            .ok_or(AppendError::Invalid(LIST_TOO_LONG))?;
        let debit = meter
            .charge(expanded_nodes)
            .map_err(|_| AppendError::BudgetExceeded)?;
        let contains_scoped_bindings =
            list.contains_scoped_bindings || expr.contains_scoped_bindings;
        let items = existing
            .concat(&PersistentList::singleton(expr), debit)
            .map_err(|_| AppendError::Invalid(LIST_TOO_LONG))?;
        Ok(Self {
            data: CodeData::InitList(items),
            expanded_nodes,
            contains_scoped_bindings,
        })
    }

    pub fn construct_type(
        db: &'db dyn HirAnalysisDb,
        ty: TypeHandle<'db>,
        inits: &Self,
    ) -> Result<Self, &'static str> {
        let count = ty.field_count(db).map_err(|e| e.message())?;
        let items = inits.init_elements()?;
        if items.len() != count {
            return Err("initializer count does not match struct or tuple field count");
        }
        let (expanded_nodes, contains_scoped_bindings) =
            items.iter().fold((1usize, false), |(nodes, scoped), item| {
                (
                    nodes.saturating_add(item.expanded_nodes),
                    scoped || item.contains_scoped_bindings,
                )
            });
        Ok(Self {
            data: CodeData::ConstructType {
                ty,
                inits: items.iter().cloned().collect(),
            },
            expanded_nodes,
            contains_scoped_bindings,
        })
    }

    pub fn construct_variant(
        db: &'db dyn HirAnalysisDb,
        variant: VariantHandle<'db>,
        inits: &Self,
    ) -> Result<Self, &'static str> {
        variant.validate(db)?;
        let count = variant.field_count(db);
        let items = inits.init_elements()?;
        if items.len() != count {
            return Err("initializer count does not match enum variant field count");
        }
        let (expanded_nodes, contains_scoped_bindings) =
            items.iter().fold((1usize, false), |(nodes, scoped), item| {
                (
                    nodes.saturating_add(item.expanded_nodes),
                    scoped || item.contains_scoped_bindings,
                )
            });
        Ok(Self {
            data: CodeData::ConstructVariant {
                variant,
                inits: items.iter().cloned().collect(),
            },
            expanded_nodes,
            contains_scoped_bindings,
        })
    }

    pub fn type_pat(
        db: &'db dyn HirAnalysisDb,
        ty: TypeHandle<'db>,
        slot: usize,
    ) -> Result<Self, &'static str> {
        let count = ty.field_count(db).map_err(|e| e.message())?;
        Ok(Self {
            data: CodeData::TypePat { ty, slot },
            expanded_nodes: count.saturating_add(1),
            contains_scoped_bindings: false,
        })
    }

    pub fn variant_pat(
        db: &'db dyn HirAnalysisDb,
        variant: VariantHandle<'db>,
        slot: usize,
    ) -> Result<Self, &'static str> {
        variant.validate(db)?;
        let count = variant.field_count(db);
        Ok(Self {
            data: CodeData::VariantPat { variant, slot },
            expanded_nodes: count.saturating_add(1),
            contains_scoped_bindings: false,
        })
    }

    pub fn field_binding(
        db: &'db dyn HirAnalysisDb,
        field: FieldHandle<'db>,
        slot: usize,
    ) -> Result<Self, &'static str> {
        field.validate(db)?;
        Ok(Self {
            data: CodeData::FieldBinding { field, slot },
            expanded_nodes: 1,
            contains_scoped_bindings: false,
        })
    }

    pub fn for_quote(
        db: &'db dyn HirAnalysisDb,
        key: crate::analysis::semantic::SemanticInstanceKey<'db>,
        expression: crate::hir_def::ExprId,
        holes: Box<[SemConstId<'db>]>,
    ) -> Result<Self, String> {
        Self::for_quote_with_kind(
            db,
            common::generation::FrozenCodeKind::Item,
            key,
            expression,
            holes,
        )
        .map_err(|(_, reason)| reason.to_string())
        .and_then(|value| value.with_elem_kinds(db).map_err(|refusal| refusal.message))
    }

    /// Checks a quotation and counts its expanded nodes. The kind of each type
    /// element is not taken yet: that expands every occurrence of a spliced
    /// list, so the caller charges `expanded_nodes` first and then calls
    /// `with_elem_kinds`.
    pub(crate) fn for_quote_with_kind(
        db: &'db dyn HirAnalysisDb,
        kind: common::generation::FrozenCodeKind,
        key: crate::analysis::semantic::SemanticInstanceKey<'db>,
        expression: crate::hir_def::ExprId,
        holes: Box<[SemConstId<'db>]>,
    ) -> Result<Self, (Option<crate::hir_def::ExprId>, &'static str)> {
        let mut value = Self {
            data: CodeData::Template {
                kind,
                key,
                expression,
                holes,
                elem_kinds: Box::new([]),
            },
            expanded_nodes: 0,
            contains_scoped_bindings: false,
        };
        let mut rejected_operand = None;
        value
            .validate_with_site(db, &mut rejected_operand)
            .map_err(|reason| (rejected_operand, reason))?;
        (value.expanded_nodes, value.contains_scoped_bindings) = value
            .expanded_node_count(db)
            .map_err(|reason| (None, reason))?;
        Ok(value)
    }

    /// Takes the kind of every type element of a freshly checked quotation.
    /// The work is proportional to the number of occurrences, so it follows
    /// the charge for `expanded_nodes`.
    pub(crate) fn with_elem_kinds(
        mut self,
        db: &'db dyn HirAnalysisDb,
    ) -> Result<Self, ElemKindRefusal> {
        let computed = self.compute_elem_kinds(db)?;
        if let CodeData::Template { elem_kinds, .. } = &mut self.data {
            *elem_kinds = computed;
        }
        Ok(self)
    }

    pub(crate) fn contains_scoped_bindings(&self) -> bool {
        self.contains_scoped_bindings
    }

    pub(crate) fn expanded_nodes(&self) -> usize {
        self.expanded_nodes
    }

    fn expanded_node_count(
        &self,
        db: &'db dyn HirAnalysisDb,
    ) -> Result<(usize, bool), &'static str> {
        match &self.data {
            CodeData::Template { holes, .. } => {
                let own_nodes = self.syntax(db)?.syntax().descendants().count();
                Ok(holes
                    .iter()
                    .fold((own_nodes, false), |(nodes, scoped), hole| {
                        match hole.value(db) {
                            SemConstValue::ItemCode { code, .. } => (
                                nodes.saturating_add(code.expanded_nodes()),
                                scoped || code.contains_scoped_bindings,
                            ),
                            _ => (nodes, scoped),
                        }
                    }))
            }
            _ => Ok((self.expanded_nodes, self.contains_scoped_bindings)),
        }
    }

    /// The kind of each element this type list or type fragment holds, in
    /// order, after expanding spreads. Empty for any other category.
    pub fn elem_kinds(&self) -> Vec<common::generation::FrozenTyKind> {
        match &self.data {
            CodeData::Template { elem_kinds, .. } => elem_kinds.to_vec(),
            CodeData::Concat { parts, .. } => parts.iter().flat_map(Self::elem_kinds).collect(),
            _ => Vec::new(),
        }
    }

    /// The kinds of the distinct fragments this list is built from. Admission
    /// depends on which kinds occur, not on how often, so it reads each shared
    /// fragment once and never expands repeated occurrences.
    fn distinct_elem_kinds(&self) -> Vec<common::generation::FrozenTyKind> {
        match &self.data {
            CodeData::Concat { parts, .. } => parts
                .iter_distinct()
                .flat_map(Self::distinct_elem_kinds)
                .collect(),
            _ => self.elem_kinds(),
        }
    }

    /// Takes the kind of every element of a type quotation from where it is
    /// known: a written type from its names where the quotation was written, `Self`
    /// from the destination, a handle from the type it was issued for, a
    /// type fragment from its own carried kind, and a spread from the list it
    /// splices. Before that, each hole is held to the kind its position expects
    /// (the hole mapping), which a hole after a list splice can be only now
    /// that the length of the list is known; the kind a hole is given is the kind
    /// its placeholder takes. A kind that `fragment_kind_admitted` does not admit
    /// is refused.
    fn compute_elem_kinds(
        &self,
        db: &'db dyn HirAnalysisDb,
    ) -> Result<Box<[common::generation::FrozenTyKind]>, ElemKindRefusal> {
        use common::generation::{FrozenCodeKind, FrozenTyKind};
        let CodeData::Template {
            kind,
            key,
            expression,
            holes,
            ..
        } = &self.data
        else {
            return Ok(Box::new([]));
        };
        if !matches!(kind, FrozenCodeKind::Ty | FrozenCodeKind::TyList) {
            return Ok(Box::new([]));
        }
        let quote = self.syntax(db)?;
        let list = quote
            .type_list()
            .ok_or("type quotation requires `quote type { .. }`")?;
        let body = key.owner(db).body(db).ok_or("quote producer has no body")?;
        let crate::hir_def::Partial::Present(crate::hir_def::Expr::ItemQuote(
            source_holes,
            written,
        )) = expression.data(db, body)
        else {
            return Err("item code does not identify a checked quote expression".into());
        };
        let scope = key.owner(db).scope();
        let args = key.subst(db).generic_args(db);
        let syntax_holes = quote_holes(&quote)?;
        let hole_value = |node: &parser::SyntaxNode| {
            syntax_holes
                .iter()
                .position(|hole| hole.syntax() == node)
                .and_then(|index| holes.get(index))
                .map(|value| value.value(db))
        };

        // The kinds each hole of the hole mapping is given, and the length of
        // every list that moves a position.
        let map = type_hole_map(db, scope, written);
        let mut supplied: std::collections::HashMap<u16, Vec<FrozenTyKind>> =
            std::collections::HashMap::new();
        for position in &map {
            let lists = position.expected.lists().iter().map(|hole| (*hole, true));
            for (hole, is_list) in std::iter::once((position.hole, position.list)).chain(lists) {
                if supplied.contains_key(&hole) {
                    continue;
                }
                if let Some(kinds) = holes
                    .get(usize::from(hole))
                    .and_then(|value| supplied_kinds(db, value.value(db), is_list))
                {
                    supplied.insert(hole, kinds);
                }
            }
        }
        let len_of = |hole: u16| supplied.get(&hole).map_or(0, Vec::len);

        // Each type a hole stands for must fit the position it stands at: the
        // twin is the handwritten type with the placeholder of that kind.
        for position in &map {
            let Some(given) = supplied.get(&position.hole) else {
                continue;
            };
            let operand = source_holes.get(usize::from(position.hole)).copied();
            let text = syntax_holes
                .get(usize::from(position.hole))
                .map(|hole| hole.syntax().text().to_string())
                .unwrap_or_default();
            for (offset, kind) in given.iter().enumerate() {
                let given_kind = thaw_kind(kind);
                // A place the constructor has no parameter for is an error of the
                // application, which is judged where the fragment is spliced.
                let Some(expected) = position.expected.kind_at(offset, &len_of) else {
                    continue;
                };
                if expected.does_match(&given_kind) {
                    continue;
                }
                let element = if position.list {
                    format!("element {} of ", offset + 1)
                } else {
                    String::new()
                };
                return Err(ElemKindRefusal {
                    operand,
                    message: format!(
                        "expected `{}` kind, but {element}`{text}` has `{}` kind",
                        expected.pretty_print(db),
                        given_kind.pretty_print(db),
                    ),
                });
            }
        }

        let mut kinds = Vec::new();
        for (index, element) in list.into_iter().enumerate() {
            if let ast::TypeKind::QuoteHole(hole) = element.kind() {
                match hole_value(hole.syntax()) {
                    Some(SemConstValue::ItemCode { code, .. }) if hole.is_spread() => {
                        kinds.extend(code.elem_kinds());
                    }
                    Some(SemConstValue::ItemCode { code, .. }) => {
                        kinds.extend(code.elem_kinds().into_iter().take(1));
                    }
                    Some(SemConstValue::Meta {
                        value: MetaValue::Type(handle),
                        ..
                    }) if !hole.is_spread() => kinds.push(freeze_kind(handle.ty().kind(db))),
                    _ => return Err("type quotation splice has no kind".into()),
                }
            } else if names_destination(&element) {
                kinds.push(FrozenTyKind::Destination);
            } else {
                let ty = written
                    .get(index)
                    .copied()
                    .flatten()
                    .ok_or("a written type has no lowered form")?;
                if ty.has_open_args(db) {
                    kinds.push(FrozenTyKind::Destination);
                } else {
                    // A bare parameter of the writer is the type the writer was
                    // instantiated with, so its kind is that type's.
                    let instantiated = match written_ty(db, scope, ty).data(db) {
                        TyData::TyParam(param) if param.is_normal() => args.get(param.idx).copied(),
                        _ => None,
                    };
                    kinds.push(match instantiated {
                        Some(arg) => freeze_kind(arg.kind(db)),
                        None => written_type_kind(db, scope, ty),
                    });
                }
            }
        }
        if kinds.iter().any(|kind| !fragment_kind_admitted(kind)) {
            return Err(FRAGMENT_KIND_NOT_ADMITTED.into());
        }
        Ok(kinds.into_boxed_slice())
    }

    pub fn producer(&self) -> crate::analysis::semantic::SemanticInstanceKey<'db> {
        match &self.data {
            CodeData::Template { key, .. } => *key,
            _ => panic!("not a template quote"),
        }
    }

    pub fn holes(&self) -> &[SemConstId<'db>] {
        match &self.data {
            CodeData::Template { holes, .. } => holes,
            _ => &[],
        }
    }

    /// Freeze this fragment into stage-independent `FrozenCode` for a probe,
    /// with the evidence of the evaluations that freezing made (a constant
    /// argument of a type that the code names is computed to hand its value on).
    /// With no derive header, captured declarations are checked from each
    /// quotation's writer scope. The caller judges the evidence where the
    /// fragment's request is written. When freezing fails the failure refuses the
    /// program, so the evidence of the attempt is not needed.
    pub fn freeze(
        &self,
        db: &'db dyn HirAnalysisDb,
        header: Option<ScopeId<'db>>,
    ) -> Result<
        (
            common::generation::FrozenCode,
            crate::analysis::semantic::PackageEvidence<'db>,
        ),
        &'static str,
    > {
        self.validate(db)?;
        let mut sink = EvidenceSink::for_query();
        let frozen = self.freeze_validated(db, header, header, &mut sink, &[]);
        let evidence = sink.finish(db);
        frozen.map(|code| (code, evidence))
    }

    /// Freeze provider output for the actual request, with the evidence of the
    /// evaluations that freezing made, as `freeze` does. The derive header, if
    /// present, separately identifies the only binders a frozen type may name.
    pub fn freeze_for_request(
        &self,
        db: &'db dyn HirAnalysisDb,
        requester: ScopeId<'db>,
        header: Option<ScopeId<'db>>,
    ) -> Result<
        (
            common::generation::FrozenCode,
            crate::analysis::semantic::PackageEvidence<'db>,
        ),
        &'static str,
    > {
        self.validate(db)?;
        let mut sink = EvidenceSink::for_query();
        let frozen = self.freeze_validated(db, header, Some(requester), &mut sink, &[]);
        let evidence = sink.finish(db);
        frozen.map(|code| (code, evidence))
    }

    fn freeze_validated(
        &self,
        db: &'db dyn HirAnalysisDb,
        header: Option<ScopeId<'db>>,
        requester: Option<ScopeId<'db>>,
        sink: &mut EvidenceSink<'db>,
        enclosing: &[usize],
    ) -> Result<common::generation::FrozenCode, &'static str> {
        use common::generation::{FrozenCode, FrozenHoleValue};
        match &self.data {
            CodeData::BindScoped {
                binder,
                token,
                body,
            } => {
                let mut local = enclosing.to_vec();
                local.push(*token);
                Ok(FrozenCode::BindScoped {
                    binder: *binder,
                    body: Box::new(body.freeze_validated(db, header, requester, sink, &local)?),
                })
            }
            CodeData::ScopedBinding {
                binder,
                token,
                label,
                declaration,
            } => {
                let depth = enclosing
                    .iter()
                    .rev()
                    .position(|current| current == token)
                    .ok_or("scoped binding escaped its callback")?;
                Ok(FrozenCode::ScopedBinding {
                    binder: *binder,
                    depth,
                    label: label.freeze(db),
                    declaration: *declaration,
                })
            }
            CodeData::StringLiteral(text) => Ok(FrozenCode::StringLiteral(text.data(db).clone())),
            CodeData::Empty { kind } => Ok(FrozenCode::Empty { kind: *kind }),
            // The frozen list keeps the shape of the evaluated one, and each
            // shared fragment is frozen once however often it occurs.
            CodeData::InitList(items) => {
                Ok(FrozenCode::InitList(items.try_map(|item| {
                    item.freeze_validated(db, header, requester, sink, enclosing)
                })?))
            }
            CodeData::Concat { kind, parts } => Ok(FrozenCode::Concat {
                kind: *kind,
                parts: parts.try_map(|part| {
                    part.freeze_validated(db, header, requester, sink, enclosing)
                })?,
            }),
            CodeData::ConstructType { ty, inits } => Ok(FrozenCode::ConstructType {
                ty: freeze_raw_ty(db, ty.ty(), header, ty.requesting_scope(), sink)?,
                inits: inits
                    .iter()
                    .map(|item| item.freeze_validated(db, header, requester, sink, enclosing))
                    .collect::<Result<Vec<_>, _>>()?,
            }),
            CodeData::ConstructVariant { variant, inits } => Ok(FrozenCode::ConstructVariant {
                variant: freeze_variant_handle(db, *variant, header, sink)?,
                inits: inits
                    .iter()
                    .map(|item| item.freeze_validated(db, header, requester, sink, enclosing))
                    .collect::<Result<Vec<_>, _>>()?,
            }),
            CodeData::TypePat { ty, slot } => Ok(FrozenCode::TypePat {
                ty: freeze_raw_ty(db, ty.ty(), header, ty.requesting_scope(), sink)?,
                slot: *slot,
            }),
            CodeData::VariantPat { variant, slot } => Ok(FrozenCode::VariantPat {
                variant: freeze_variant_handle(db, *variant, header, sink)?,
                slot: *slot,
            }),
            CodeData::FieldBinding { field, slot } => Ok(FrozenCode::FieldBinding {
                field: freeze_field_handle(db, *field, header, sink)?,
                slot: *slot,
            }),
            CodeData::Template {
                kind,
                key,
                holes,
                elem_kinds,
                ..
            } => {
                let captures = self.freeze_captures(db, header, requester, sink)?;
                let body = key.owner(db).body(db).ok_or("quote producer has no body")?;
                let quote_file = body
                    .top_mod(db)
                    .file(db)
                    .url(db)
                    .ok_or("quote producer has no source URL")?;
                let quote = self.syntax(db)?;
                let producer_block = producer_block_range(&quote);
                let producer_module = quote
                    .syntax()
                    .ancestors()
                    .find_map(ast::Mod::cast)
                    .map(|module| module.syntax().text_range());
                let holes = holes
                    .iter()
                    .map(|value| match value.value(db) {
                        SemConstValue::Scalar { ty, value } => {
                            Ok(FrozenHoleValue::Scalar(freeze_scalar(db, *ty, value)?))
                        }
                        SemConstValue::Meta { value, .. } => match value {
                            MetaValue::Type(handle) => Ok(FrozenHoleValue::Type(
                                freeze_type_handle(db, *handle, header, sink)?,
                            )),
                            MetaValue::Field(handle) => Ok(FrozenHoleValue::Field(
                                freeze_field_handle(db, *handle, header, sink)?,
                            )),
                            MetaValue::Ident(handle) => {
                                Ok(FrozenHoleValue::Ident(handle.freeze(db)))
                            }
                            MetaValue::Variant(_) => {
                                Err("enum variant identity cannot be spliced directly")
                            }
                        },
                        SemConstValue::ItemCode { code, .. } => Ok(FrozenHoleValue::Code(
                            code.freeze_validated(db, header, requester, sink, enclosing)?,
                        )),
                        _ => Err("unsupported quotation splice value"),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(FrozenCode::Template {
                    kind: *kind,
                    quote_file,
                    quote_range: quote.syntax().text_range(),
                    producer_module,
                    producer_block,
                    holes,
                    elem_kinds: elem_kinds.to_vec(),
                    captures,
                })
            }
        }
    }

    /// The type arguments the producing function was instantiated with, for each
    /// of its type parameters that the written types of this type quotation name.
    /// The arguments are frozen as any type is: one that names a parameter that
    /// is not the requesting header's is refused there.
    fn freeze_captures(
        &self,
        db: &'db dyn HirAnalysisDb,
        header: Option<ScopeId<'db>>,
        requester: Option<ScopeId<'db>>,
        sink: &mut EvidenceSink<'db>,
    ) -> Result<Vec<(String, common::generation::FrozenTy)>, &'static str> {
        use common::generation::FrozenCodeKind;
        let CodeData::Template {
            kind,
            key,
            expression,
            ..
        } = &self.data
        else {
            return Ok(Vec::new());
        };
        if !matches!(kind, FrozenCodeKind::Ty | FrozenCodeKind::TyList) {
            return Ok(Vec::new());
        }
        let quote = self.syntax(db)?;
        let Some(list) = quote.type_list() else {
            return Ok(Vec::new());
        };
        let body = key.owner(db).body(db).ok_or("quote producer has no body")?;
        let crate::hir_def::Partial::Present(crate::hir_def::Expr::ItemQuote(_, written)) =
            expression.data(db, body)
        else {
            return Err("item code does not identify a checked quote expression");
        };
        let scope = key.owner(db).scope();
        let args = key.subst(db).generic_args(db);
        let mut captures: Vec<(String, common::generation::FrozenTy)> = Vec::new();
        for (index, element) in list.into_iter().enumerate() {
            if matches!(element.kind(), ast::TypeKind::QuoteHole(_)) || names_destination(&element)
            {
                continue;
            }
            let ty = written
                .get(index)
                .copied()
                .flatten()
                .ok_or("a written type has no lowered form")?;
            for param in writer_type_params(db, written_ty(db, scope, ty)) {
                let name = param.name.data(db).to_string();
                if captures.iter().any(|(captured, _)| *captured == name) {
                    continue;
                }
                let arg = args
                    .get(param.idx)
                    .copied()
                    .ok_or("a type parameter of the quotation's function has no type argument")?;
                captures.push((
                    name,
                    freeze_raw_ty(db, arg, header, requester.unwrap_or(scope), sink)?,
                ));
            }
        }
        Ok(captures)
    }

    pub fn syntax(&self, db: &'db dyn HirAnalysisDb) -> Result<ast::QuoteExpr, &'static str> {
        let CodeData::Template {
            key, expression, ..
        } = &self.data
        else {
            return Err("code value has no authored quote syntax");
        };
        let body = key.owner(db).body(db).ok_or("quote producer has no body")?;
        let HirOrigin::Raw(ptr) = body.source_map(db).expr_map.node_to_source(*expression) else {
            return Err("item code must retain its authored quote origin");
        };
        let root = crate::lower::top_mod_ast(db, body.top_mod(db));
        let ast::ExprKind::Quote(quote) = ptr.to_node(root.syntax()).kind() else {
            return Err("item code source is not a quotation");
        };
        Ok(quote)
    }

    pub(crate) fn validate(&self, db: &'db dyn HirAnalysisDb) -> Result<(), &'static str> {
        self.validate_with_site(db, &mut None)
    }

    fn validate_with_site(
        &self,
        db: &'db dyn HirAnalysisDb,
        rejected_operand: &mut Option<crate::hir_def::ExprId>,
    ) -> Result<(), &'static str> {
        use common::generation::FrozenCodeKind;
        match &self.data {
            CodeData::BindScoped { body, .. } => return body.validate(db),
            CodeData::ScopedBinding { label, .. } => return label.validate(db),
            CodeData::Empty { .. } | CodeData::StringLiteral(_) => return Ok(()),
            // A fragment shared by several occurrences is checked once.
            CodeData::InitList(items) => {
                for item in items.iter_distinct() {
                    if item.kind() != FrozenCodeKind::Expr {
                        return Err("init list entry must be `Code<Expr>`");
                    }
                    item.validate(db)?;
                }
                return Ok(());
            }
            CodeData::Concat { kind, parts } => {
                for part in parts.iter_distinct() {
                    if part.kind() != *kind {
                        return Err("concatenated fragments must have the list kind");
                    }
                    part.validate(db)?;
                }
                return Ok(());
            }
            CodeData::ConstructType { ty, inits } => {
                let count = ty.field_count(db).map_err(|e| e.message())?;
                if inits.len() != count {
                    return Err("initializer count does not match struct or tuple field count");
                }
                for item in inits {
                    if item.kind() != FrozenCodeKind::Expr {
                        return Err("initializer entry must be `Code<Expr>`");
                    }
                    item.validate(db)?;
                }
                return Ok(());
            }
            CodeData::ConstructVariant { variant, inits } => {
                variant.validate(db)?;
                if inits.len() != variant.field_count(db) {
                    return Err("initializer count does not match enum variant field count");
                }
                for item in inits {
                    if item.kind() != FrozenCodeKind::Expr {
                        return Err("initializer entry must be `Code<Expr>`");
                    }
                    item.validate(db)?;
                }
                return Ok(());
            }
            CodeData::TypePat { ty, .. } => {
                ty.field_count(db).map_err(|e| e.message())?;
                return Ok(());
            }
            CodeData::VariantPat { variant, .. } => {
                variant.validate(db)?;
                return Ok(());
            }
            CodeData::FieldBinding { field, .. } => {
                field.validate(db)?;
                return Ok(());
            }
            CodeData::Template { .. } => {}
        }
        let CodeData::Template {
            kind,
            key,
            expression,
            holes,
            ..
        } = &self.data
        else {
            unreachable!();
        };
        let body = key.owner(db).body(db).ok_or("quote producer has no body")?;
        let crate::hir_def::Partial::Present(crate::hir_def::Expr::ItemQuote(source_holes, _)) =
            expression.data(db, body)
        else {
            return Err("item code does not identify a checked quote expression");
        };
        if source_holes.len() != holes.len() {
            return Err("item code splice arity differs from its source");
        }
        let quote = self.syntax(db)?;
        let syntax_holes = quote_holes(&quote)?;
        if syntax_holes.len() != holes.len() {
            return Err("item code splice arity differs from its source");
        }
        let all_code_hole_block = matches!(
            *kind,
            FrozenCodeKind::Item | FrozenCodeKind::Arm | FrozenCodeKind::Where
        ) && is_all_code_hole_block(db, &quote, holes, *kind);

        for ((syntax_hole, value), &operand) in
            syntax_holes.iter().zip(holes.iter()).zip(source_holes)
        {
            crate::analysis::semantic::consts::verify_sem_const_shape(db, *value)?;
            let slot = hole_slot(&quote, syntax_hole, *kind)?;
            slot.admits_value(value.value(db))
                .inspect_err(|_| *rejected_operand = Some(operand))?;
            if matches!(slot, HoleSlot::Type { .. } | HoleSlot::TySpread) {
                hole_kinds_admitted(db, value.value(db))
                    .inspect_err(|_| *rejected_operand = Some(operand))?;
            }
        }
        match *kind {
            FrozenCodeKind::Item => {
                if all_code_hole_block {
                    return Ok(());
                }
                let (children, allow_members) = if let Some(items) = quote.item_list() {
                    (items.syntax().children(), true)
                } else {
                    let block = quote
                        .body()
                        .ok_or("item quotation requires item declarations")?;
                    (block.syntax().children(), false)
                };
                for child in children {
                    if ast::Item::cast(child.clone()).is_some_and(|item| item.kind().is_some()) {
                        continue;
                    }
                    if allow_members
                        && (ast::TraitItem::can_cast(child.kind())
                            || ast::QuoteHole::can_cast(child.kind()))
                    {
                        continue;
                    }
                    return Err("item quotation requires declarations, members, or item splices");
                }
            }
            FrozenCodeKind::Arm => {
                if quote.arm_list().is_none() && !all_code_hole_block {
                    return Err("match-arm quotation requires match arms");
                }
            }
            FrozenCodeKind::Where => {
                if quote.where_clause().is_none() && !all_code_hole_block {
                    return Err("where-clause quotation requires where predicates");
                }
            }
            FrozenCodeKind::Expr => {
                if quote.item_list().is_some()
                    || quote.arm_list().is_some()
                    || quote.where_clause().is_some()
                    || quote.body().is_none()
                {
                    return Err("expression quotation requires a block expression body");
                }
            }
            FrozenCodeKind::Pat => {
                let valid_pat_block = quote.body().is_some_and(|block| {
                    block.items().next().is_none() && block.stmts().count() == 1
                });
                if quote.pattern().is_none() && !valid_pat_block {
                    return Err("pattern quotation requires a pattern");
                }
            }
            FrozenCodeKind::Ty | FrozenCodeKind::TyList => {
                let Some(list) = quote.type_list() else {
                    return Err("type quotation requires `quote type { .. }`");
                };
                if matches!(*kind, FrozenCodeKind::Ty) {
                    let mut types = list.into_iter();
                    let one_plain_type = matches!(
                        (types.next(), types.next()),
                        (Some(first), None)
                            if !matches!(first.kind(), ast::TypeKind::QuoteHole(hole) if hole.is_spread())
                    );
                    if !one_plain_type {
                        return Err("a type fragment holds exactly one type");
                    }
                }
            }
            FrozenCodeKind::Params
            | FrozenCodeKind::Fields
            | FrozenCodeKind::PatFields
            | FrozenCodeKind::Variants
            | FrozenCodeKind::MsgVariants
            | FrozenCodeKind::RecvArms
            | FrozenCodeKind::Uses
            | FrozenCodeKind::Stmts => {
                if quote_declaration_list(&quote)
                    .and_then(|list| declaration_list_kind(list.kind()))
                    != Some(*kind)
                {
                    return Err("declaration list quotation has the wrong list category");
                }
            }
            FrozenCodeKind::Init => {
                return Err("`Code<Init>` fragments must be built with `empty` and `push_init`");
            }
        }
        Ok(())
    }
}

/// Authored site of a lowered derive request, independent of its stage.
pub fn derive_request_site<'db>(
    db: &'db dyn HirAnalysisDb,
    impl_trait: crate::hir_def::ImplTrait<'db>,
) -> Option<RequestSite> {
    impl_trait.derive_provider(db)?;
    let HirOrigin::Raw(ptr) = impl_trait.origin(db) else {
        return None;
    };
    Some(RequestSite::Header(ptr.syntax_node_ptr().text_range()))
}

fn derive_plan<'db>(
    db: &'db dyn HirAnalysisDb,
    impl_trait: crate::hir_def::ImplTrait<'db>,
) -> Option<&'db common::generation::FrozenGenerationRequest> {
    let site = derive_request_site(db, impl_trait)?;
    let top_mod = impl_trait.top_mod(db);
    common::generation::plans_for(db, top_mod.file(db), top_mod.stage(db))
        .and_then(|file_gen| file_gen.members.get(&site))
}

/// Whether `impl_trait` is a derive request whose Stage-1 interface equations
/// (`type` and `shape` members) have not yet been computed in its module's
/// current generation stage.
pub fn is_interface_pending<'db>(
    db: &'db dyn HirAnalysisDb,
    impl_trait: crate::hir_def::ImplTrait<'db>,
) -> bool {
    impl_trait.derive_provider(db).is_some()
        && matches!(impl_trait.origin(db), HirOrigin::Raw(_))
        && derive_plan(db, impl_trait)
            .and_then(|plan| plan.derive_members())
            .is_none()
}

/// Whether `impl_trait` is a derive request whose Stage-2 member bodies
/// (`fn` and `const` members) have not yet been generated in its module's
/// current generation stage.
pub fn is_body_pending<'db>(
    db: &'db dyn HirAnalysisDb,
    impl_trait: crate::hir_def::ImplTrait<'db>,
) -> bool {
    impl_trait.derive_provider(db).is_some()
        && matches!(impl_trait.origin(db), HirOrigin::Raw(_))
        && derive_plan(db, impl_trait)
            .and_then(|plan| plan.derive_members())
            .is_none_or(|members| members.body.is_none())
}

/// Whether `impl_trait` is an explicit derive request whose stage plan has not
/// been supplied in this module's current generation stage.
pub(crate) fn is_unfulfilled_derive_request<'db>(
    db: &'db dyn HirAnalysisDb,
    impl_trait: crate::hir_def::ImplTrait<'db>,
) -> bool {
    is_interface_pending(db, impl_trait) || is_body_pending(db, impl_trait)
}

/// If `impl_trait` implements `core::derive::Derive` and defines an explicit
/// `requires` method, returns that method so callers can reject computed
/// requirement overrides at their definition.
pub fn derive_requires_override<'db>(
    db: &'db dyn HirAnalysisDb,
    impl_trait: crate::hir_def::ImplTrait<'db>,
) -> Option<crate::hir_def::Func<'db>> {
    let derive_trait = crate::analysis::ty::corelib::resolve_core_trait(
        db,
        impl_trait.scope(),
        &["derive", "Derive"],
    )?;
    if impl_trait.trait_def(db) != Some(derive_trait) {
        return None;
    }
    impl_trait.methods(db).find(|func| {
        func.name(db)
            .to_opt()
            .is_some_and(|name| name.data(db) == "requires")
    })
}

/// The declaration diagnostic shared by checking and provider admission.
pub fn derive_requires_diagnostic<'db>(
    requires_fn: crate::hir_def::Func<'db>,
    impl_trait: crate::hir_def::ImplTrait<'db>,
) -> crate::analysis::ty::diagnostics::ImplDiag<'db> {
    crate::analysis::ty::diagnostics::ImplDiag::DeriveRequiresNotSupported {
        primary: requires_fn.span().into(),
        header: impl_trait.span().into(),
    }
}

/// Scope of the authored `mod` written at `range` in `module`.
pub fn authored_mod_scope<'db>(
    db: &'db dyn HirAnalysisDb,
    module: crate::hir_def::TopLevelMod<'db>,
    range: parser::TextRange,
) -> Option<ScopeId<'db>> {
    authored_mod(db, module, range).map(|mod_| mod_.scope())
}

pub fn authored_mod<'db>(
    db: &'db dyn HirAnalysisDb,
    module: crate::hir_def::TopLevelMod<'db>,
    range: parser::TextRange,
) -> Option<crate::hir_def::Mod<'db>> {
    module.all_mods(db).iter().copied().find(|mod_| {
        matches!(mod_.origin(db), HirOrigin::Raw(pointer)
                if pointer.syntax_node_ptr().text_range() == range)
    })
}

/// Recover the lowered `ImplTrait` for an authored derive header in `module`.
pub fn authored_derive_request<'db>(
    db: &'db dyn HirAnalysisDb,
    module: crate::hir_def::TopLevelMod<'db>,
    ast: &parser::ast::ImplTrait,
) -> Option<crate::hir_def::ImplTrait<'db>> {
    let root = crate::core::lower::top_mod_ast(db, module);
    module
        .all_impl_traits(db)
        .iter()
        .copied()
        .find(|implementation| {
            let HirOrigin::Raw(ptr) = implementation.origin(db) else {
                return false;
            };
            implementation.scope().syntax_top_mod(db) == module
                && ptr.to_node(root.syntax()).syntax().text_range() == ast.syntax().text_range()
        })
}

/// The selected executable method and proof-derived evidence for a module request.
pub struct NativeModuleProvider<'db> {
    pub key: crate::analysis::semantic::SemanticInstanceKey<'db>,
    pub admission_evidence: crate::analysis::semantic::PackageEvidence<'db>,
}

pub fn native_module_provider<'db>(
    db: &'db dyn HirAnalysisDb,
    request: crate::hir_def::Mod<'db>,
) -> Result<NativeModuleProvider<'db>, NativeDeriveProviderError<'db>> {
    use crate::analysis::ty::{
        const_ty::ConstBodyLowering,
        corelib::resolve_core_trait,
        evidence::{Evidence, ambiguous_provider_impls},
        trait_def::{ImplementorOrigin, TraitInstId},
        trait_resolution::{PredicateListId, TraitSolveCx},
        ty_check::{
            admit_ground_type_application, retained_bound_requirements,
            written_module_provider_check, written_module_provider_evidence,
        },
        ty_error::check_written_ty,
        ty_lower::lower_hir_ty,
    };
    use crate::span::types::LazyTySpan;

    let hir_ty = request
        .generate_provider_ty(db)
        .ok_or("missing module provider path")?;
    let parent = request
        .scope()
        .parent_item(db)
        .ok_or("module request has no parent")?;
    let scope = parent.scope();
    let assumptions = PredicateListId::empty_list(db);
    let path_span = request.span().generate_provider();
    let mut diagnostics: Vec<_> = check_written_ty(
        db,
        scope,
        hir_ty,
        LazyTySpan::from_written_path(path_span.clone()),
        assumptions,
        ConstBodyLowering::Eager,
    )
    .into_iter()
    .map(Into::into)
    .collect();
    diagnostics.extend(written_module_provider_check(db, request));
    if !diagnostics.is_empty() {
        return Err(NativeDeriveProviderError::ModuleWrittenPath(diagnostics));
    }
    let ty = lower_hir_ty(db, hir_ty, scope, assumptions);
    if crate::analysis::ty::type_fn::contains_computed_application(db, ty) {
        return Err(NativeDeriveProviderError::ProviderType {
            message: "the provider of a module request must be written as a concrete type or an alias of one; a type computed by a type function cannot select a provider",
            span: path_span.into(),
        });
    }
    let mut evidence = crate::analysis::semantic::EvidenceSink::for_query();
    evidence.union(db, written_module_provider_evidence(db, request));
    evidence.union(
        db,
        admit_ground_type_application(db, ty, parent, path_span.clone().into())
            .map_err(NativeDeriveProviderError::Provider)?,
    );

    let protocol = resolve_core_trait(db, scope, &["meta", "Generate"])
        .ok_or("missing canonical core::meta::Generate protocol")?;
    let goal = TraitInstId::new_simple(db, protocol, vec![ty]);
    let context = TraitSolveCx::new(db, scope).with_assumptions(assumptions);
    if ambiguous_provider_impls(db, context, goal).len() > 1 {
        return Err("more than one implementation of core::meta::Generate applies".into());
    }
    let method = protocol
        .method_defs(db)
        .get(&IdentId::new(db, "generate".to_string()))
        .copied()
        .ok_or("canonical Generate protocol has no generate method")?;
    let missing_provider = || {
        NativeDeriveProviderError::Message(format!(
            "`{}` has no applicable executable implementation of core::meta::Generate",
            ty.pretty_print(db),
        ))
    };
    let callee = crate::analysis::semantic::generated_callee(
        db,
        scope,
        assumptions,
        method,
        Some(goal),
        &[],
    )
    .map_err(|_| missing_provider())?;
    let proof = callee.evidence.ok_or_else(&missing_provider)?;
    let Evidence::Impl { selected, .. } = proof.data(db) else {
        return Err(missing_provider());
    };
    let ImplementorOrigin::Hir(implementation) = selected.origin(db) else {
        return Err(missing_provider());
    };
    if crate::analysis::ty::ty_check::AuthoredOperation::impl_syntax(db, implementation).is_none() {
        return Err(missing_provider());
    }
    retained_bound_requirements(
        db,
        proof,
        goal,
        scope,
        path_span.into(),
        false,
        &mut evidence,
    )
    .map_err(|(_, diags)| NativeDeriveProviderError::ModuleWrittenPath(diags))?;
    Ok(NativeModuleProvider {
        key: callee.key,
        admission_evidence: evidence.finish(db),
    })
}

/// Admitted provider resolution for one authored derive header: finalized
/// Stage-1 (`interface`) and Stage-2 (`derive`) provider methods together with
/// the compiler-issued `core::meta::Type` subject handle.
#[derive(Clone, Debug)]
pub struct NativeDeriveProvider<'db> {
    pub interface_provider: crate::analysis::semantic::SemanticInstanceKey<'db>,
    pub derive_provider: crate::analysis::semantic::SemanticInstanceKey<'db>,
    pub proof: crate::analysis::ty::evidence::EvidenceId<'db>,
    pub implementation: crate::analysis::ty::ty_check::AuthoredSyntax,
    pub input: TypeHandle<'db>,
    pub header_scope: ScopeId<'db>,
    pub admission_evidence: crate::analysis::semantic::PackageEvidence<'db>,
}

#[derive(Debug)]
pub enum NativeDeriveProviderError<'db> {
    Message(String),
    ModuleWrittenPath(Vec<crate::analysis::ty::diagnostics::FuncBodyDiag<'db>>),
    ProviderType {
        message: &'static str,
        span: crate::span::DynLazySpan<'db>,
    },
    InvalidProviderDeclaration,
    FamilyFormation {
        operation: Option<crate::analysis::ty::ty_check::AuthoredOperation>,
        diagnostic: Box<crate::analysis::ty::diagnostics::TyDiagCollection<'db>>,
    },
    FamilyDeclaration {
        operation: crate::analysis::ty::ty_check::AuthoredOperation,
        diagnostics: Vec<crate::analysis::ty::diagnostics::TyDiagCollection<'db>>,
        request: crate::hir_def::ImplTrait<'db>,
        request_diagnostics: Vec<crate::analysis::ty::diagnostics::TyDiagCollection<'db>>,
    },
    Ambiguous {
        request: crate::hir_def::ImplTrait<'db>,
        candidates: Vec<crate::hir_def::ImplTrait<'db>>,
        conflicts: Vec<(
            crate::analysis::ty::ty_check::AuthoredOperation,
            crate::analysis::ty::diagnostics::TyDiagCollection<'db>,
        )>,
        /// The refusal of a family that cannot form, when that is why more
        /// than one provider matches.
        reason: Option<Box<crate::analysis::ty::diagnostics::TyDiagCollection<'db>>>,
    },
    WrittenPath {
        request: crate::hir_def::ImplTrait<'db>,
        diagnostics: Vec<crate::analysis::ty::diagnostics::FuncBodyDiag<'db>>,
    },
    WrittenHeader {
        message: &'static str,
        request: crate::hir_def::ImplTrait<'db>,
        diagnostics: Vec<crate::analysis::ty::diagnostics::TyDiagCollection<'db>>,
    },
    Target(crate::analysis::ty::ty_check::GroundTypeAdmissionError<'db>),
    Provider(crate::analysis::ty::ty_check::GroundTypeAdmissionError<'db>),
    RequiresOverride {
        requires_fn: crate::hir_def::Func<'db>,
        impl_trait: crate::hir_def::ImplTrait<'db>,
    },
}

impl From<String> for NativeDeriveProviderError<'_> {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

impl From<&str> for NativeDeriveProviderError<'_> {
    fn from(message: &str) -> Self {
        Self::Message(message.into())
    }
}

/// The type of a well-formed written provider path.
#[derive(Clone, Copy, Debug)]
pub struct WrittenDeriveProviderType<'db>(
    TyId<'db>,
    crate::analysis::semantic::PackageEvidence<'db>,
);

/// Check the bare provider path independently of the requested trait and subject.
pub fn native_derive_provider_type<'db>(
    db: &'db dyn HirAnalysisDb,
    request: crate::hir_def::ImplTrait<'db>,
) -> Result<WrittenDeriveProviderType<'db>, NativeDeriveProviderError<'db>> {
    use crate::analysis::{
        name_resolution::PathRes,
        ty::{
            const_ty::{ConstBodyLowering, LoweringContext},
            ty_check::{written_provider_evidence, written_provider_type_check},
            ty_def::InvalidCause,
            ty_error::{check_written_ty, first_invalid_ty_cause},
            ty_lower::lower_hir_ty_with_minter,
        },
    };
    use crate::span::types::LazyTySpan;

    let hir_ty = request
        .derive_provider_ty(db)
        .ok_or("invalid derive provider path")?;
    let scope = request.scope();
    let assumptions = crate::core::semantic::param_env(db, request.into());
    let span = request.span().derive_provider();
    let diagnostics = check_written_ty(
        db,
        scope,
        hir_ty,
        LazyTySpan::from_written_path(span.clone()),
        assumptions,
        ConstBodyLowering::Eager,
    );
    let requirements = written_provider_type_check(db, request);
    if !diagnostics.is_empty() || !requirements.is_empty() {
        return Err(NativeDeriveProviderError::WrittenPath {
            request,
            diagnostics: diagnostics
                .into_iter()
                .map(Into::into)
                .chain(requirements)
                .collect(),
        });
    }
    let lowering = LoweringContext::new().recording_resolutions();
    let ty = lower_hir_ty_with_minter(db, hir_ty, scope, assumptions, &lowering);
    let message = if ty.has_invalid(db) {
        if matches!(first_invalid_ty_cause(db, ty), Some(InvalidCause::Other))
            && (lowering.default_diagnostic_owner().is_some()
                || lowering
                    .into_resolutions()
                    .into_iter()
                    .any(|(_, resolution)| {
                        let PathRes::TyAlias(alias, applied, Some(_)) = resolution else {
                            return false;
                        };
                        // Alias lowering uses Other for an invalid declaration target
                        // so its ordinary declaration check owns the report.
                        matches!(alias.alias.origin(db), crate::span::HirOrigin::Raw(_))
                            && matches!(
                                alias.alias_to.skip_binder().invalid_cause(db),
                                Some(InvalidCause::Other)
                            )
                            && matches!(applied.invalid_cause(db), Some(InvalidCause::Other))
                    }))
        {
            return Err(NativeDeriveProviderError::InvalidProviderDeclaration);
        }
        "invalid derive provider type. Check its type and constant arguments"
    } else if crate::analysis::ty::type_fn::contains_computed_application(db, ty) {
        // Provider selection: the provider must be identifiable before either
        // generation stage, so it is written as a concrete type or an alias of
        // one. `ty` is lowered, not normalized, so a computed application
        // written directly or reached through an alias is still visible here.
        "the provider of a derive request must be written as a concrete type or an alias of one; a type computed by a type function cannot select a provider"
    } else if !ty.is_star_kind(db) {
        "derive provider type needs all of its type and constant arguments"
    } else {
        return Ok(WrittenDeriveProviderType(
            ty,
            written_provider_evidence(db, request),
        ));
    };
    Err(NativeDeriveProviderError::ProviderType {
        message,
        span: span.into(),
    })
}

fn find_requires_override_in_evidence<'db>(
    db: &'db dyn HirAnalysisDb,
    evidence: crate::analysis::ty::evidence::EvidenceId<'db>,
) -> Option<(crate::hir_def::Func<'db>, crate::hir_def::ImplTrait<'db>)> {
    use crate::analysis::ty::{evidence::Evidence, trait_def::ImplementorOrigin};
    match evidence.data(db) {
        Evidence::Assumption(_) => None,
        Evidence::Impl {
            selected, conds, ..
        } => {
            if let ImplementorOrigin::Hir(impl_trait) = selected.origin(db)
                && let Some(requires_fn) = derive_requires_override(db, impl_trait)
            {
                return Some((requires_fn, impl_trait));
            }
            conds
                .iter()
                .find_map(|&cond| find_requires_override_in_evidence(db, cond))
        }
    }
}

pub(crate) fn written_derive_header_diags<'db>(
    db: &'db dyn HirAnalysisDb,
    request: crate::hir_def::ImplTrait<'db>,
    failure: Option<crate::analysis::ty::trait_lower::TraitRefLowerError<'db>>,
) -> Vec<crate::analysis::ty::diagnostics::TyDiagCollection<'db>> {
    let mut diagnostics = request.written_impl_head_diags(db);
    if let Some(error) = failure
        && !matches!(
            error,
            crate::analysis::ty::trait_lower::TraitRefLowerError::Ignored
        )
    {
        if matches!(
            error,
            crate::analysis::ty::trait_lower::TraitRefLowerError::ComputedTypeInHeader
        ) {
            // `trait_ref_failure_diag` leaves this cause to the header rule's
            // own diagnostic, which names it instead of a failed lookup.
            diagnostics.extend(crate::analysis::ty::type_fn::impl_header_diagnostic(
                db, request,
            ));
        }
        diagnostics.extend(request.trait_ref_failure_diag(
            db,
            request.modifiers(db).derive_trait_ref.into(),
            error,
        ));
    }
    diagnostics
}

fn failed_derive_family_declaration<'db>(
    db: &'db dyn HirAnalysisDb,
    request: crate::hir_def::ImplTrait<'db>,
    request_diagnostics: Vec<crate::analysis::ty::diagnostics::TyDiagCollection<'db>>,
) -> Option<NativeDeriveProviderError<'db>> {
    use crate::analysis::{
        name_resolution::resolve_valid_trait_path,
        ty::{
            const_ty::LoweringContext,
            family_fault::{
                const_param_declaration_reports, first_invalid_const_param,
                first_non_plain_const_param,
            },
            ty_check::AuthoredOperation,
        },
    };
    let path = request.modifiers(db).derive_trait_ref?.path(db).to_opt()?;
    let scope = request.scope();
    let assumptions = crate::core::semantic::param_env(db, request.into());
    let trait_ = resolve_valid_trait_path(db, path, scope, assumptions, &LoweringContext::new())?;
    let parameter = first_non_plain_const_param(db, trait_)
        .or_else(|| first_invalid_const_param(db, trait_).map(|(parameter, _)| parameter))?;
    if !const_param_declaration_reports(db, trait_, parameter.param_idx) {
        return None;
    }
    let owner = GenericParamOwner::Trait(trait_);
    let diagnostics =
        owner.diags_const_param_types_in(db, [owner.param_view(db, parameter.param_idx)]);
    Some(NativeDeriveProviderError::FamilyDeclaration {
        operation: AuthoredOperation::const_param_declaration(db, trait_, parameter.param_idx)?,
        diagnostics,
        request,
        request_diagnostics,
    })
}

/// The checked written coordinates of a refused application. These arguments
/// identify a rejected occurrence without forming a family or proving a goal.
struct RefusedFamilyKey<'db> {
    trait_: crate::hir_def::Trait<'db>,
    args: Vec<TyId<'db>>,
    bindings: Vec<(crate::analysis::ty::trait_def::AssocBinding<'db>, TyId<'db>)>,
}

impl<'db> RefusedFamilyKey<'db> {
    fn argument_types(&self, receiver: TyId<'db>) -> Vec<TyId<'db>> {
        std::iter::once(receiver)
            .chain(self.args.iter().copied())
            .chain(self.bindings.iter().map(|&(_, value)| value))
            .collect()
    }
}

struct RefusedCandidateArguments<'db> {
    args: Vec<TyId<'db>>,
    constraints: crate::analysis::ty::trait_resolution::PredicateListId<'db>,
}

impl<'db> TyVisitable<'db> for RefusedCandidateArguments<'db> {
    fn visit_with<V>(&self, visitor: &mut V)
    where
        V: TyVisitor<'db> + ?Sized,
    {
        self.args.visit_with(visitor);
        self.constraints.visit_with(visitor);
    }
}

impl<'db> TyFoldable<'db> for RefusedCandidateArguments<'db> {
    fn super_fold_with<F>(self, db: &'db dyn HirAnalysisDb, folder: &mut F) -> Self
    where
        F: crate::analysis::ty::fold::TyFolder<'db>,
    {
        Self {
            args: self.args.fold_with(db, folder),
            constraints: self.constraints.fold_with(db, folder),
        }
    }
}

fn refused_family_key<'db>(
    db: &'db dyn HirAnalysisDb,
    path: crate::hir_def::PathId<'db>,
    scope: ScopeId<'db>,
    assumptions: crate::analysis::ty::trait_resolution::PredicateListId<'db>,
    trait_: crate::hir_def::Trait<'db>,
) -> Option<RefusedFamilyKey<'db>> {
    use crate::analysis::ty::{
        const_ty::LoweringContext,
        family_fault::{FamilyFault, family_faults, refused_family_params},
        trait_lower::lower_trait_ref_parts,
    };
    let lowering = LoweringContext::new();
    if family_faults(db, trait_, path, scope, assumptions, &lowering)
        .iter()
        .any(|fault| !matches!(fault, FamilyFault::NonPlainConstParam { .. }))
    {
        return None;
    }
    let parts = lower_trait_ref_parts(db, path, scope, assumptions, trait_, &lowering);
    if parts.has_non_arguments
        || parts.assoc_kind_err.is_some()
        || parts.bindings.values().any(|ty| ty.has_invalid(db))
    {
        return None;
    }
    let args = refused_family_params(db, trait_, path, scope, assumptions, &lowering)
        .into_iter()
        .map(|slot| slot?.argument)
        .collect::<Option<Vec<_>>>()?;
    let mut bindings: Vec<_> = parts.bindings.into_iter().collect();
    bindings.sort_by(|(lhs, _), (rhs, _)| lhs.canonical_cmp(db, rhs));
    Some(RefusedFamilyKey {
        trait_,
        args,
        bindings,
    })
}

fn select_refused_provider<'db>(
    db: &'db dyn HirAnalysisDb,
    request: crate::hir_def::ImplTrait<'db>,
    protocol: crate::hir_def::Trait<'db>,
    provider: TyId<'db>,
    path: crate::hir_def::PathId<'db>,
    trait_: crate::hir_def::Trait<'db>,
    parameter: usize,
) -> RefusedProviderSelection<'db> {
    use crate::analysis::{
        name_resolution::resolve_valid_trait_path,
        ty::{
            const_ty::LoweringContext,
            diagnostics::{TyDiagCollection, TyLowerDiag},
            evidence::prove,
            trait_def::{ingot_trait_env, unify_candidate_arguments},
            trait_resolution::{TraitSolveCx, constraint::collect_candidate_constraints},
            ty_check::AuthoredOperation,
            ty_error::trait_ref_arg_diags,
            unify::UnificationTable,
        },
    };
    use crate::hir_def::{GenericArg, TypeKind};

    let scope = request.scope();
    let assumptions = crate::core::semantic::param_env(db, request.into());
    let Some(key) = refused_family_key(db, path, scope, assumptions, trait_).map(Box::new) else {
        return RefusedProviderSelection::NoCandidate;
    };
    let goal_arguments = key.argument_types(provider);
    if goal_arguments.iter().any(|ty| ty.has_var(db)) {
        return RefusedProviderSelection::NoCandidate;
    }
    let solve_cx = TraitSolveCx::new(db, scope).with_assumptions(assumptions);
    let (primary, secondary) = TraitSolveCx::search_ingots_for_trait_inputs(
        db,
        request.top_mod(db).ingot(db),
        protocol.ingot(db),
        provider,
        || &[],
    );
    // Use the same candidate index as ordinary selection, before it drops
    // headers whose family cannot form. An exact match is evidence only for
    // the location of a refused operation.
    let mut seen = rustc_hash::FxHashSet::default();
    let candidates = std::iter::once(primary)
        .chain(secondary)
        .flat_map(|ingot| {
            ingot_trait_env(db, ingot)
                .authored_impls_for_trait(protocol)
                .to_vec()
        })
        .filter(|&implementation| seen.insert(implementation))
        .filter_map(|implementation| {
            let reference = implementation.hir_trait_ref(db).to_opt()?;
            let outer = reference.path(db).to_opt()?;
            let [GenericArg::Type(arg)] = outer.generic_args(db).data(db).as_slice() else {
                return None;
            };
            let TypeKind::TraitFamily(family_reference) = arg.ty.to_opt()?.data(db) else {
                return None;
            };
            let written = family_reference.to_opt()?.path(db).to_opt()?;
            let scope = implementation.scope();
            let assumptions = crate::core::semantic::param_env(db, implementation.into());
            let candidate_trait =
                resolve_valid_trait_path(db, written, scope, assumptions, &LoweringContext::new())?;
            if candidate_trait != key.trait_ {
                return None;
            }
            let candidate = refused_family_key(db, written, scope, assumptions, candidate_trait)?;
            if candidate.args.len() != key.args.len()
                || !candidate
                    .bindings
                    .iter()
                    .map(|(binding, _)| binding)
                    .eq(key.bindings.iter().map(|(binding, _)| binding))
            {
                return None;
            }
            let constraints =
                collect_candidate_constraints(db, implementation.into()).instantiate_identity();
            let receiver =
                implementation.admissible_candidate_receiver(db, protocol, constraints)?;
            let candidate_args = candidate.argument_types(receiver);
            if candidate_args.iter().any(|ty| ty.has_var(db)) {
                return None;
            }
            // Freshen every written coordinate and the impl's conditions
            // together, as in an ordinary candidate attempt. This match
            // produces no trait instance for the refused family.
            let mut table = UnificationTable::new(db);
            let instantiated = table.instantiate_with_fresh_vars(RefusedCandidateArguments {
                args: candidate_args,
                constraints,
            });
            unify_candidate_arguments(&mut table, &instantiated.args, &goal_arguments)?;
            let constraints = instantiated.constraints.fold_with(db, &mut table);
            if constraints
                .list(db)
                .iter()
                .any(|&condition| prove(db, solve_cx, condition).is_none())
            {
                return None;
            }
            Some((implementation, reference, outer, assumptions))
        });
    let mut matched: Vec<_> = candidates.collect();
    if matched.len() > 1 {
        return RefusedProviderSelection::Ambiguous(
            matched
                .into_iter()
                .map(|(implementation, ..)| implementation)
                .collect(),
        );
    }
    let Some((implementation, reference, outer, assumptions)) = matched.pop() else {
        return RefusedProviderSelection::NoCandidate;
    };
    let occurrence = provider_family_argument_span(db, implementation, outer);
    let formation = trait_ref_arg_diags(
        db,
        reference,
        implementation.span().trait_ref(),
        implementation.scope(),
        assumptions,
    )
    .into_iter()
    .find(|diagnostic| {
        matches!(
            diagnostic,
            TyDiagCollection::Ty(TyLowerDiag::FamilyNonPlainConstParam {
                span, trait_: origin, param_idx, ..
            }) if *origin == trait_ && *param_idx == parameter && *span == occurrence
        )
    })
    .zip(AuthoredOperation::family_formation(
        db,
        implementation,
        trait_,
        parameter,
    ));
    match formation {
        Some((diagnostic, operation)) => RefusedProviderSelection::Unique(operation, diagnostic),
        None => RefusedProviderSelection::NoCandidate,
    }
}

/// The outcome of matching a refused family request against the provider
/// headers whose family cannot form. A match produces no proof.
enum RefusedProviderSelection<'db> {
    NoCandidate,
    Unique(
        crate::analysis::ty::ty_check::AuthoredOperation,
        crate::analysis::ty::diagnostics::TyDiagCollection<'db>,
    ),
    /// Every candidate that matched, in index order.
    Ambiguous(Vec<crate::hir_def::ImplTrait<'db>>),
}

pub(crate) fn provider_family_argument_span<'db>(
    db: &'db dyn HirAnalysisDb,
    implementation: crate::hir_def::ImplTrait<'db>,
    outer: crate::hir_def::PathId<'db>,
) -> crate::span::DynLazySpan<'db> {
    implementation
        .span()
        .trait_ref()
        .path()
        .segment(outer.segment_index(db))
        .generic_args()
        .arg(0)
        .into_type_arg()
        .ty()
        .into()
}

/// Admit the written target independently of resolving the provider type.
pub fn native_derive_target<'db>(
    db: &'db dyn HirAnalysisDb,
    request: crate::hir_def::ImplTrait<'db>,
) -> Result<
    (
        TypeHandle<'db>,
        crate::analysis::semantic::PackageEvidence<'db>,
    ),
    NativeDeriveProviderError<'db>,
> {
    let goal = request.candidate_derive_trait_inst(db).map_err(|failure| {
        let diagnostics = written_derive_header_diags(db, request, Some(failure));
        if let Some(cause) = failed_derive_family_declaration(db, request, diagnostics.clone()) {
            return cause;
        }
        if !diagnostics.is_empty() {
            return NativeDeriveProviderError::WrittenHeader {
                message: "invalid derive target",
                request,
                diagnostics,
            };
        }
        let message = if matches!(request.ty(db).data(db), TyData::TyParam(_)) {
            "a derive header cannot implement a trait for a bare type parameter: `impl<T> Trait for T` applies to every type that meets its bounds; write this implementation by hand"
        } else {
            "cannot resolve the requested trait and target: the trait must be in scope, and a header cannot implement a trait of another package for a type of another package"
        };
        NativeDeriveProviderError::from(message)
    })?;

    let target = goal.args(db)[0];
    let origin = request.into();
    let scope = request.scope();
    let target_span = request.span().ty().into();

    let header = (!crate::analysis::ty::const_ty::ty_is_fully_ground(db, target)).then_some(origin);
    let evidence = crate::analysis::ty::ty_check::admit_derive_subject(
        db,
        target,
        origin,
        target_span,
        header,
    )
    .map_err(NativeDeriveProviderError::Target)?;

    TypeHandle::for_subject(db, target, scope)
        .map(|input| (input, evidence))
        .map_err(|cause| cause.message().into())
}

/// The one ambiguity result of provider selection, for valid and refused
/// applications alike. An ordinary coherence conflict between exactly two of
/// the matched candidates owns that pair; otherwise the request reports one
/// ambiguity naming every matched candidate. `reason` is the refusal of a
/// family that cannot form, recorded as the cause of the ambiguity.
fn ambiguous_provider_error<'db>(
    db: &'db dyn HirAnalysisDb,
    request: crate::hir_def::ImplTrait<'db>,
    candidates: Vec<crate::hir_def::ImplTrait<'db>>,
    reason: Option<Box<crate::analysis::ty::diagnostics::TyDiagCollection<'db>>>,
) -> NativeDeriveProviderError<'db> {
    use crate::analysis::ty::{
        diagnostics::{TraitLowerDiag, TyDiagCollection},
        ty_check::AuthoredOperation,
    };

    let mut conflicts = Vec::new();
    for implementation in &candidates {
        for diagnostic in implementation.diags_implementor_validity(db).1 {
            let TyDiagCollection::TraitLower(TraitLowerDiag::ConflictTraitImpl {
                primary,
                conflict_with,
            }) = &diagnostic
            else {
                continue;
            };
            if candidates.contains(primary)
                && candidates.contains(conflict_with)
                && let Some(operation) =
                    AuthoredOperation::impl_conflict(db, *primary, *conflict_with)
                && !conflicts.iter().any(|(existing, _)| *existing == operation)
            {
                conflicts.push((operation, diagnostic));
            }
        }
    }
    NativeDeriveProviderError::Ambiguous {
        request,
        candidates,
        conflicts,
        reason,
    }
}

/// Resolve a provider through the ordinary trait solver against the written
/// trait family key after the request's subject has been admitted.
#[cold]
#[inline(never)]
pub fn native_derive_provider<'db>(
    db: &'db dyn HirAnalysisDb,
    request: crate::hir_def::ImplTrait<'db>,
    (input, target_evidence): (
        TypeHandle<'db>,
        crate::analysis::semantic::PackageEvidence<'db>,
    ),
    WrittenDeriveProviderType(provider_ty, written_evidence): WrittenDeriveProviderType<'db>,
) -> Result<NativeDeriveProvider<'db>, NativeDeriveProviderError<'db>> {
    use crate::analysis::ty::{
        corelib::resolve_core_trait,
        evidence::{Evidence, ambiguous_provider_impls},
        trait_def::{MethodArgMapError, TraitInstId},
        trait_resolution::TraitSolveCx,
        ty_check::{
            GroundTypeAdmissionKind, admit_ground_type_application, admit_header_type_application,
        },
    };

    let origin = request.into();
    let scope = request.scope();
    let provider_span: crate::span::DynLazySpan<'db> = request.span().derive_provider().into();
    let assumptions = crate::core::semantic::param_env(db, origin);
    let type_error = |message| NativeDeriveProviderError::ProviderType {
        message,
        span: provider_span.clone(),
    };
    let symbolic = provider_ty.has_param(db);
    let application_evidence = if symbolic {
        admit_header_type_application(db, provider_ty, origin, provider_span.clone())
    } else {
        admit_ground_type_application(db, provider_ty, origin, provider_span.clone())
    }
    .map_err(|error| match error.kind {
        GroundTypeAdmissionKind::Declaration => {
            NativeDeriveProviderError::InvalidProviderDeclaration
        }
        GroundTypeAdmissionKind::UnsupportedInput if symbolic => type_error(
            "derive provider arguments must be concrete or use parameters of this header",
        ),
        _ => NativeDeriveProviderError::Provider(error),
    })?;

    let derive = resolve_core_trait(db, scope, &["derive", "Derive"])
        .ok_or("missing canonical derive protocol")?;
    let trait_ref = request
        .modifiers(db)
        .derive_trait_ref
        .or_else(|| request.trait_ref(db).to_opt())
        .ok_or("cannot resolve the requested trait family")?;
    let path = trait_ref
        .path(db)
        .to_opt()
        .ok_or("cannot resolve the requested trait family")?;
    let family = crate::analysis::ty::ty_lower::lower_trait_family(
        db,
        crate::hir_def::Partial::Present(trait_ref),
        scope,
        assumptions,
        &crate::analysis::ty::const_ty::LoweringContext::new(),
    );
    if family.has_invalid(db) {
        let message = format!(
            "cannot lower the requested trait family `{}`",
            path.pretty_print(db),
        );
        if let Some(crate::analysis::ty::ty_def::InvalidCause::Family(fault)) =
            family.invalid_cause(db)
            && let crate::analysis::ty::family_fault::FamilyFault::NonPlainConstParam {
                trait_,
                param_idx,
                ..
            } = *fault
        {
            if let Some(cause) = failed_derive_family_declaration(db, request, Vec::new()) {
                return Err(cause);
            }
            let refusal = Box::new(fault.diag(|_| request.span().trait_ref().into()));
            return Err(
                match select_refused_provider(
                    db,
                    request,
                    derive,
                    provider_ty,
                    path,
                    trait_,
                    param_idx,
                ) {
                    RefusedProviderSelection::Unique(operation, diagnostic) => {
                        NativeDeriveProviderError::FamilyFormation {
                            operation: Some(operation),
                            diagnostic: Box::new(diagnostic),
                        }
                    }
                    RefusedProviderSelection::Ambiguous(candidates) => {
                        ambiguous_provider_error(db, request, candidates, Some(refusal))
                    }
                    RefusedProviderSelection::NoCandidate => {
                        NativeDeriveProviderError::FamilyFormation {
                            operation: None,
                            diagnostic: refusal,
                        }
                    }
                },
            );
        }
        if let Some(cause) = failed_derive_family_declaration(db, request, Vec::new()) {
            return Err(cause);
        }
        return Err(message.into());
    }

    let inst = TraitInstId::new_simple(db, derive, vec![provider_ty, family]);
    let solve_cx = TraitSolveCx::new(db, scope).with_assumptions(assumptions);
    let candidates = ambiguous_provider_impls(db, solve_cx, inst);
    if candidates.len() > 1 {
        return Err(ambiguous_provider_error(db, request, candidates, None));
    }
    let interface_method = derive
        .method_defs(db)
        .get(&IdentId::new(db, "interface".to_string()))
        .copied()
        .ok_or("canonical Derive protocol has no interface method")?;
    let derive_method = derive
        .method_defs(db)
        .get(&IdentId::new(db, "derive".to_string()))
        .copied()
        .ok_or("canonical Derive protocol has no derive method")?;

    let abstract_provider = || {
        type_error(
            "the derive provider must select an implementation with available code. A header bound alone does not supply provider code",
        )
    };
    let map_callee_err = |cause: MethodArgMapError<'db>| match cause {
        MethodArgMapError::MissingBody if matches!(provider_ty.data(db), TyData::TyParam(_)) => {
            abstract_provider()
        }
        MethodArgMapError::MissingBody => {
            let family = inst.args(db)[1].pretty_print(db);
            NativeDeriveProviderError::Message(format!(
                "`{provider}` has no `impl Derive<{family}>` that applies",
                provider = provider_ty.pretty_print(db),
            ))
        }
        MethodArgMapError::SignatureMismatch {
            body,
            nominal_signature,
            body_signature,
            ..
        } => {
            if let Some(crate::hir_def::ItemKind::ImplTrait(implementation)) =
                body.scope().parent_item(db)
            {
                use crate::diagnosable::Diagnosable;
                let diagnostics = implementation.diags(db);
                if !diagnostics.is_empty() {
                    return NativeDeriveProviderError::WrittenHeader {
                        message: "invalid derive provider implementation",
                        request: implementation,
                        diagnostics,
                    };
                }
            }
            NativeDeriveProviderError::Message(format!(
                "the derive provider method has an incompatible signature. Expected {nominal_signature}, found {body_signature}",
            ))
        }
        MethodArgMapError::DeclaredOnly(_) => {
            type_error("the selected derive provider's code is still being generated")
        }
        _ => NativeDeriveProviderError::Message(format!(
            "the provider method could not be applied for Derive<{}>",
            inst.args(db)[1].pretty_print(db),
        )),
    };

    let interface_finalized = crate::analysis::semantic::generated_callee(
        db,
        scope,
        assumptions,
        interface_method,
        Some(inst),
        &[],
    )
    .map_err(map_callee_err)?;
    let derive_finalized = crate::analysis::semantic::generated_callee(
        db,
        scope,
        assumptions,
        derive_method,
        Some(inst),
        &[],
    )
    .map_err(map_callee_err)?;

    let proof = derive_finalized
        .evidence
        .ok_or("provider application has no retained proof")?;
    if matches!(proof.data(db), Evidence::Assumption(_)) {
        return Err(abstract_provider());
    }
    if interface_finalized.evidence != Some(proof) {
        return Err("derive interface and body must use the same provider implementation".into());
    }
    let implementation = match proof.data(db) {
        Evidence::Impl { selected, .. } => match selected.origin(db) {
            crate::analysis::ty::trait_def::ImplementorOrigin::Hir(implementation) => {
                crate::analysis::ty::ty_check::AuthoredOperation::impl_syntax(db, implementation)
            }
            _ => None,
        },
        Evidence::Assumption(_) => None,
    }
    .ok_or("the selected derive provider has no authored implementation identity")?;
    if let Some((requires_fn, impl_trait)) = find_requires_override_in_evidence(db, proof) {
        return Err(NativeDeriveProviderError::RequiresOverride {
            requires_fn,
            impl_trait,
        });
    }
    let mut evidence = crate::analysis::semantic::EvidenceSink::for_query();
    evidence.union(db, written_evidence);
    evidence.union(db, target_evidence);
    evidence.union(db, application_evidence);
    crate::analysis::ty::ty_check::retained_bound_requirements(
        db,
        proof,
        inst,
        scope,
        provider_span,
        true,
        &mut evidence,
    )
    .map_err(|(cause, diagnostics)| {
        NativeDeriveProviderError::Provider(
            crate::analysis::ty::ty_check::GroundTypeAdmissionError {
                kind: crate::analysis::ty::ty_check::GroundTypeAdmissionKind::Bound {
                    goal: inst,
                    cause,
                },
                diagnostics,
            },
        )
    })?;

    Ok(NativeDeriveProvider {
        interface_provider: interface_finalized.key,
        derive_provider: derive_finalized.key,
        proof,
        implementation,
        input,
        header_scope: scope,
        admission_evidence: evidence.finish(db),
    })
}

#[cfg(test)]
mod fragment_kind_tests {
    use super::{
        Expected, fragment_kind_admitted, freeze_kind, kind_after, param_kind, relaxation,
        thaw_kind,
    };
    use crate::analysis::ty::ty_def::Kind;
    use common::generation::FrozenTyKind;

    fn constructor<'db>() -> Kind<'db> {
        Kind::Abs(Box::new((Kind::Star, Kind::Star)))
    }

    #[test]
    fn every_kind_is_carried_and_one_function_admits() {
        let star = Kind::Star;
        let constructor = constructor();
        let higher = Kind::Abs(Box::new((constructor.clone(), Kind::Star)));
        assert_eq!(freeze_kind(&star), FrozenTyKind::Star);
        let carried = freeze_kind(&constructor);
        assert_eq!(
            carried,
            FrozenTyKind::Arrow(Box::new(FrozenTyKind::Star), Box::new(FrozenTyKind::Star))
        );
        // A constructor keeps its own kind through the carried form, so
        // admitting it is a change to `fragment_kind_admitted` alone.
        assert!(matches!(freeze_kind(&higher), FrozenTyKind::Arrow(param, _) if *param == carried));
        assert!(fragment_kind_admitted(&FrozenTyKind::Star));
        assert!(fragment_kind_admitted(&FrozenTyKind::Destination));
        assert!(!fragment_kind_admitted(&carried));
        assert!(!fragment_kind_admitted(&freeze_kind(&higher)));
        assert!(!fragment_kind_admitted(&FrozenTyKind::Other));
    }

    #[test]
    fn a_kind_survives_being_carried_and_taken_back() {
        let higher = Kind::Abs(Box::new((constructor(), Kind::Star)));
        for kind in [Kind::Star, constructor(), higher] {
            assert_eq!(thaw_kind(&freeze_kind(&kind)), kind);
        }
        // A kind decided where the fragment is spliced constrains nothing yet.
        assert!(Kind::Star.does_match(&thaw_kind(&FrozenTyKind::Destination)));
        assert!(constructor().does_match(&thaw_kind(&FrozenTyKind::Destination)));
    }

    /// The single function is the only limit: relaxing it admits the
    /// constructor and nothing else changes, and the limit returns with the guard.
    #[test]
    fn relaxing_the_one_function_admits_a_constructor_and_only_that() {
        let carried = freeze_kind(&constructor());
        let higher = freeze_kind(&Kind::Abs(Box::new((constructor(), Kind::Star))));
        assert!(!fragment_kind_admitted(&carried));
        {
            let _guard = relaxation::admit_constructors();
            assert!(fragment_kind_admitted(&carried));
            assert!(fragment_kind_admitted(&FrozenTyKind::Star));
            assert!(!fragment_kind_admitted(&higher));
            assert!(!fragment_kind_admitted(&FrozenTyKind::Other));
        }
        assert!(!fragment_kind_admitted(&carried));
    }

    /// What a position expects follows the ordinary application rule, and a
    /// position after a list splice moves with the length of the list.
    #[test]
    fn a_position_expects_the_parameter_kind_of_its_constructor() {
        // `Hk<F, U> where F: * -> *`: `(* -> *) -> * -> *`.
        let hk = Kind::Abs(Box::new((
            constructor(),
            Kind::Abs(Box::new((Kind::Star, Kind::Star))),
        )));
        assert_eq!(param_kind(&hk, 0), Some(constructor()));
        assert_eq!(param_kind(&hk, 1), Some(Kind::Star));
        assert_eq!(param_kind(&hk, 2), None);
        assert_eq!(kind_after(&hk, 1), Some(constructor()));
        assert_eq!(kind_after(&hk, 2), Some(Kind::Star));
        assert_eq!(kind_after(&hk, 3), None);
        // An unknown constructor expects nothing of its arguments.
        assert_eq!(param_kind(&Kind::Any, 4), Some(Kind::Any));

        // `Q<A, B, F> where F: * -> *` with a list splice before the third place.
        let q = Kind::Abs(Box::new((
            Kind::Star,
            Kind::Abs(Box::new((
                Kind::Star,
                Kind::Abs(Box::new((constructor(), Kind::Star))),
            ))),
        )));
        let after_list = Expected::Argument {
            head: q,
            index: 1,
            lists: vec![7],
        };
        assert_eq!(after_list.kind_at(0, &|_| 0), Some(Kind::Star));
        assert_eq!(after_list.kind_at(0, &|_| 1), Some(constructor()));
        assert_eq!(after_list.kind_at(0, &|_| 2), None);
        assert_eq!(
            Expected::Each(Kind::Star).kind_at(3, &|_| 9),
            Some(Kind::Star)
        );
    }
}

/// The control for the limit being one function: the programs below are written
/// with a constructor fragment and a constructor position, which the production
/// set refuses at admission. With only `fragment_kind_admitted` relaxed, they are
/// accepted or refused by the position that holds each splice, as the handwritten
/// twin `Hk<Option, u8>` is, and every result for a kind of `*` is unchanged.
#[cfg(test)]
mod relaxed_admission_tests {
    use super::relaxation;
    use crate::analysis::{
        semantic::{EvalOutcome, GenericSubst, eval_body_owner_const_with_args},
        ty::ty_check::BodyOwner,
    };
    use crate::test_db::{HirAnalysisTestDb, find_func};

    const SOURCE: &str = r#"
use core::meta::{Code, Ty, Type, type_of}

struct Hk<F, U> where F: * -> * { val: F<U> }
struct Pair2<A, B> { first: A, second: B }

const fn constructor() -> Code<Ty> { quote type { Option } }
const fn at_constructor() -> Code<Ty> {
    let t = constructor()
    quote type { Hk<${t}, u8> }
}
const fn at_star() -> Code<Ty> {
    let t = constructor()
    quote type { Pair2<${t}, u8> }
}
const fn in_tuple() -> Code<Ty> {
    let t = constructor()
    quote type { (u8, ${t}) }
}
const fn star_at_star() -> Code<Ty> {
    let t = quote type { u16 }
    quote type { Pair2<${t}, u8> }
}
const fn handle_at_constructor() -> Code<Ty> {
    let h = type_of<u8>()
    quote type { Hk<${h}, u8> }
}
"#;

    fn outcome(name: &str) -> Result<String, String> {
        let mut db = HirAnalysisTestDb::default();
        let file = db.new_stand_alone("relaxed_admission.fe".into(), SOURCE);
        let (module, _) = db.top_mod(file);
        let func = find_func(&db, module, name);
        let owner = BodyOwner::Func(func, None);
        match eval_body_owner_const_with_args(
            &db,
            owner,
            GenericSubst::for_body_owner(&db, owner, Vec::new()),
            Vec::new(),
        )
        .outcome
        {
            EvalOutcome::Ready(value) => Ok(value.pretty_print(&db)),
            other => Err(format!("{other:?}")),
        }
    }

    #[test]
    fn a_constructor_fragment_is_held_to_its_position_once_admitted() {
        let _admitted = relaxation::admit_constructors();
        // A constructor at a constructor position is the twin of `Hk<Option, u8>`.
        assert!(outcome("constructor").is_ok());
        assert!(
            outcome("at_constructor").is_ok(),
            "{:?}",
            outcome("at_constructor")
        );
        // The same fragment at a position that takes `*`, or in a tuple, is refused
        // by the position, with the kinds the handwritten twin names.
        for name in ["at_star", "in_tuple"] {
            let refusal = outcome(name).expect_err(name);
            assert!(
                refusal.contains("expected `*` kind, but `${t}` has `(* -> *)` kind"),
                "{name}: {refusal}"
            );
        }
        // Nothing for a kind of `*` changes.
        assert!(outcome("star_at_star").is_ok());
        // A handle of kind `*` at a constructor position is refused with the
        // twin's kinds, not by a fixed kind of the placeholder.
        let refusal = outcome("handle_at_constructor").expect_err("handle");
        assert!(
            refusal.contains("expected `(* -> *)` kind, but `${h}` has `*` kind"),
            "{refusal}"
        );
    }

    #[test]
    fn the_production_set_still_refuses_a_constructor_fragment_at_admission() {
        // Not relaxed: only the admission function says no, and the position of a
        // value of kind `*` is judged as in the relaxed run.
        assert!(outcome("star_at_star").is_ok());
        let refusal = outcome("handle_at_constructor").expect_err("handle");
        assert!(
            refusal.contains("expected `(* -> *)` kind, but `${h}` has `*` kind"),
            "{refusal}"
        );
    }
}
