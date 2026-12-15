use super::{
    AuthoredScope, Body, GenericArg, GenericArgListId, IdentId, Partial, PathId, PathKind,
};
use crate::HirDb;

#[salsa::interned]
#[derive(Debug)]
pub struct TypeId<'db> {
    pub data: TypeKind<'db>,
}

impl<'db> TypeId<'db> {
    pub fn as_path(self, db: &'db dyn HirDb) -> Option<PathId<'db>> {
        match self.data(db) {
            TypeKind::Path(path) => path.to_opt(),
            _ => None,
        }
    }

    /// The type under a parameter's outer mode: `T` for `mut T`, `ref T`
    /// and `own T`.
    pub fn without_mode(self, db: &'db dyn HirDb) -> Partial<Self> {
        match self.data(db) {
            TypeKind::Mode(_, inner) => *inner,
            _ => Partial::Present(self),
        }
    }

    /// Whether the type mentions `mut?` anywhere.
    pub fn mentions_maybe_mut(self, db: &dyn HirDb) -> bool {
        let mentions =
            |ty: &Partial<TypeId>| ty.to_opt().is_some_and(|ty| ty.mentions_maybe_mut(db));
        match self.data(db) {
            TypeKind::Mode(TypeMode::MaybeMut, _) => true,
            TypeKind::Mode(_, inner) | TypeKind::Ptr(inner) | TypeKind::Array(inner, _) => {
                mentions(inner)
            }
            TypeKind::Tuple(elems) => elems.data(db).iter().any(mentions),
            TypeKind::Path(path) => path.to_opt().is_some_and(|path| {
                (0..path.len(db)).any(|idx| {
                    path.segment(db, idx).is_some_and(|segment| {
                        segment
                            .generic_args(db)
                            .data(db)
                            .iter()
                            .any(|arg| match arg {
                                GenericArg::Type(arg) => mentions(&arg.ty),
                                GenericArg::AssocType(arg) => mentions(&arg.ty),
                                GenericArg::Const(_) | GenericArg::Mode(_) | GenericArg::Infer => {
                                    false
                                }
                            })
                    })
                })
            }),
            TypeKind::AuthoredField(field) => field
                .bound_type(db)
                .is_some_and(|ty| ty.mentions_maybe_mut(db)),
            TypeKind::Primitive(..)
            | TypeKind::Never
            | TypeKind::TraitFamily(_)
            | TypeKind::QuotePlaceholder(..) => false,
        }
    }

    /// Whether an argument list written in the type holds a list splice whose
    /// length is not known where the type is written (see
    /// `GenericArgListId::open`). The arity and the kind of every application
    /// around it are decided where the list is expanded.
    pub fn has_open_args(self, db: &dyn HirDb) -> bool {
        let open = |ty: &Partial<TypeId>| ty.to_opt().is_some_and(|ty| ty.has_open_args(db));
        match self.data(db) {
            TypeKind::Mode(_, inner) | TypeKind::Ptr(inner) | TypeKind::Array(inner, _) => {
                open(inner)
            }
            TypeKind::Tuple(elems) => elems.data(db).iter().any(open),
            TypeKind::Path(path) => path.to_opt().is_some_and(|path| {
                (0..path.len(db)).any(|idx| {
                    path.segment(db, idx).is_some_and(|segment| {
                        if let PathKind::QualifiedType { type_, .. } = segment.kind(db) {
                            return type_.has_open_args(db);
                        }
                        let args = segment.generic_args(db);
                        args.open(db)
                            || args.data(db).iter().any(|arg| match arg {
                                GenericArg::Type(arg) => open(&arg.ty),
                                GenericArg::AssocType(arg) => open(&arg.ty),
                                GenericArg::Const(_) | GenericArg::Mode(_) | GenericArg::Infer => {
                                    false
                                }
                            })
                    })
                })
            }),
            TypeKind::AuthoredField(_)
            | TypeKind::Primitive(..)
            | TypeKind::Never
            | TypeKind::TraitFamily(_)
            | TypeKind::QuotePlaceholder(..) => false,
        }
    }

    pub fn is_self_ty(self, db: &dyn HirDb) -> bool {
        match self.data(db) {
            TypeKind::Path(path) => {
                (|| Some(path.to_opt()?.as_ident(db)?.data(db) == "Self"))().unwrap_or(false)
            }
            TypeKind::Mode(_, inner) => inner.to_opt().is_some_and(|ty| ty.is_self_ty(db)),
            _ => false,
        }
    }

    pub fn fallback_self_ty(db: &'db dyn HirDb) -> Self {
        Self::new(
            db,
            TypeKind::Path(Partial::Present(PathId::from_ident(
                db,
                IdentId::make_self_ty(db),
            ))),
        )
    }

    pub fn pretty_print(self, db: &'db dyn HirDb) -> String {
        let print_ty = |t: &Partial<TypeId>| {
            t.to_opt()
                .map_or("<missing>".into(), |t| t.pretty_print(db))
        };

        match self.data(db) {
            TypeKind::Ptr(t) => format!("*{}", print_ty(t)),
            TypeKind::Mode(mode, t) => format!("{} {}", mode.keyword(), print_ty(t)),
            TypeKind::Path(p) => p
                .to_opt()
                .map_or_else(|| "<missing>".into(), |p| p.pretty_print(db)),
            TypeKind::Tuple(tup) => {
                let elems = tup
                    .data(db)
                    .iter()
                    .map(print_ty)
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("({elems})")
            }
            TypeKind::Array(t, len_body) => {
                let elem_ty = print_ty(t);
                let len_str = len_body.to_opt().map_or_else(
                    || "<missing>".into(),
                    |body| {
                        use crate::hir_def::{Expr, LitKind};
                        // Try to get the body expression and print it
                        let expr_id = body.expr(db);
                        match body.exprs(db).get(expr_id).and_then(|e| e.clone().to_opt()) {
                            Some(Expr::Lit(LitKind::Int(int_id))) => int_id.data(db).to_string(),
                            _ => "<expr>".into(),
                        }
                    },
                );
                format!("[{elem_ty}; {len_str}]")
            }
            TypeKind::Primitive(primitive, args) => {
                format!("{}{}", primitive.name(db).data(db), args.pretty_print(db))
            }
            TypeKind::Never => "!".into(),
            TypeKind::TraitFamily(reference) => reference.to_opt().map_or_else(
                || "<missing>".into(),
                |reference| format!("trait {}", reference.pretty_print(db)),
            ),
            TypeKind::AuthoredField(field) => field
                .bound_type(db)
                .map_or_else(|| "<missing>".into(), |ty| ty.pretty_print(db)),
            TypeKind::QuotePlaceholder(name, _) => name.data(db).to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypeMode {
    Mut,
    /// `mut?`: the item's mode, `ref` or `mut` by its use.
    MaybeMut,
    Ref,
    Own,
}

impl TypeMode {
    pub fn keyword(self) -> &'static str {
        match self {
            TypeMode::Mut => "mut",
            TypeMode::MaybeMut => "mut?",
            TypeMode::Ref => "ref",
            TypeMode::Own => "own",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum TypeKind<'db> {
    Ptr(Partial<TypeId<'db>>),
    Mode(TypeMode, Partial<TypeId<'db>>),
    Path(Partial<PathId<'db>>),
    TraitFamily(Partial<super::TraitRefId<'db>>),
    Primitive(super::prim_ty::PrimTy, GenericArgListId<'db>),
    Tuple(TupleTypeId<'db>),
    /// The first `TypeId` is the element type, the second `Body` is the length.
    Array(Partial<TypeId<'db>>, Partial<Body<'db>>),
    Never,
    AuthoredField(AuthoredFieldType<'db>),
    /// A stand-in for what a quotation does not know where it is written: a
    /// splice, a list splice in a tuple, or the destination's `Self`. It is
    /// printed by its source text and has an open kind: only the position that
    /// applies it constrains it where it is written, and the kind it is given
    /// is taken from the value where that is known. It is never a type the
    /// author did not write.
    QuotePlaceholder(IdentId<'db>, QuotePlaceholderRole),
}

/// What a `TypeKind::QuotePlaceholder` stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuotePlaceholderRole {
    /// A splice `${..}`. `hole` is its index among the holes of the quotation,
    /// in source order, so that two holes with the same text stay distinct.
    Splice { hole: u16 },
    /// A list splice `${..xs}` that stands among the elements of a tuple type.
    /// In an argument list a list splice is recorded by the list instead
    /// (`GenericArgListId::lists`).
    Spread { hole: u16 },
    /// The destination's `Self` or one of its members: its kind and the kind
    /// its position needs are judged where the fragment is spliced.
    Destination,
}

#[salsa::interned]
#[derive(Debug)]
pub struct AuthoredFieldType<'db> {
    #[returns(copy)]
    pub record: AuthoredScope<'db>,
    #[returns(copy)]
    pub variant: Option<usize>,
    #[returns(copy)]
    pub index: usize,
}

impl<'db> AuthoredFieldType<'db> {
    pub fn bound_type(self, db: &'db dyn HirDb) -> Option<TypeId<'db>> {
        crate::core::lower::authored_field_type(db, self)
    }
}

/// Where an element of a lowered tuple type or generic argument list was
/// written.
///
/// A list splice `${..xs}` expands to as many elements as the list it splices
/// holds, so the position of an element in the lowered list is not its position
/// in the syntax. Each element keeps its own origin, and an error in it is
/// located there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub enum ElemOrigin<'db> {
    /// At this index of the list written in the syntax being lowered.
    Written(usize),
    /// In the text of the fragment that a list splice expanded: the node that wrote
    /// this element, in the quotation it belongs to.
    Spliced(super::GeneratedMemberSyntax<'db>),
}

/// The origin of element `idx` of a list with these `origins`. An empty list of
/// origins stands for elements written in order.
pub(crate) fn elem_origin<'db>(origins: &[ElemOrigin<'db>], idx: usize) -> ElemOrigin<'db> {
    origins
        .get(idx)
        .copied()
        .unwrap_or(ElemOrigin::Written(idx))
}

/// The origins to keep for lowered elements: none when every element was written at
/// its own index, which is every list without a list splice.
pub(crate) fn kept_origins<'db>(origins: Vec<ElemOrigin<'db>>) -> Vec<ElemOrigin<'db>> {
    if origins
        .iter()
        .enumerate()
        .all(|(idx, origin)| *origin == ElemOrigin::Written(idx))
    {
        Vec::new()
    } else {
        origins
    }
}

#[salsa::interned]
#[derive(Debug)]
pub struct TupleTypeId<'db> {
    pub data: Vec<Partial<TypeId<'db>>>,
    /// Where each element was written; empty when element `i` was written at
    /// index `i` of the syntax.
    pub origins: Vec<ElemOrigin<'db>>,
}

impl<'db> TupleTypeId<'db> {
    /// A tuple whose elements were written in order.
    pub fn plain(db: &'db dyn HirDb, data: Vec<Partial<TypeId<'db>>>) -> Self {
        Self::new(db, data, Vec::new())
    }

    /// The origin of element `idx`.
    pub fn origin(self, db: &'db dyn HirDb, idx: usize) -> ElemOrigin<'db> {
        elem_origin(self.origins(db), idx)
    }

    /// The span of element `idx`, given the span of the tuple type as written.
    pub fn elem_span(
        self,
        db: &'db dyn HirDb,
        span: crate::span::types::LazyTupleTypeSpan<'db>,
        idx: usize,
    ) -> crate::span::types::LazyTySpan<'db> {
        match self.origin(db, idx) {
            ElemOrigin::Written(index) => span.elem_ty(index),
            ElemOrigin::Spliced(syntax) => span.spliced_elem(db, syntax),
        }
    }

    pub fn to_ty(self, db: &'db dyn HirDb) -> TypeId<'db> {
        TypeId::new(db, TypeKind::Tuple(self))
    }

    pub fn len(self, db: &dyn HirDb) -> usize {
        self.data(db).len()
    }
}
