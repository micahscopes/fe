use common::ingot::IngotKind;
use parser::ast::{self, GenericArgsOwner, prelude::*};

use super::FileLowerCtxt;
use crate::core::hir_def::{
    AssocTypeGenericArg, AuthoredFieldType, AuthoredScope, Body, ElemOrigin, GenericArg,
    GenericArgListId, IdentId, ItemKind, Partial, PathId, PathKind, QuotePlaceholderRole,
    TraitRefId, TupleTypeId, TypeGenericArg, TypeId, TypeKind, TypeMode, params::ConstGenericArg,
    types::kept_origins,
};

impl<'db> TypeId<'db> {
    pub(super) fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::Type) -> Self {
        if ctxt.writer_side() {
            // Where the quotation is written a splice and the destination are
            // not known: each is a placeholder named by its own text and of an
            // open kind, never a type the author did not write. A splice records
            // which hole it is, so that what its position expects of it can be
            // kept with that hole.
            let role = if let ast::TypeKind::QuoteHole(hole) = ast.kind() {
                let hole_index = ctxt.writer_hole(hole.syntax().text_range());
                Some(if hole.is_spread() {
                    QuotePlaceholderRole::Spread { hole: hole_index }
                } else {
                    QuotePlaceholderRole::Splice { hole: hole_index }
                })
            } else if starts_with_self(&ast) {
                Some(QuotePlaceholderRole::Destination)
            } else {
                None
            };
            if let Some(role) = role {
                let text = ast.syntax().text().to_string();
                let name = IdentId::new(ctxt.db(), text.trim().to_string());
                return TypeId::new(ctxt.db(), TypeKind::QuotePlaceholder(name, role));
            }
        }
        let kind = match ast.kind() {
            ast::TypeKind::QuoteHole(hole) => match ctxt.current_hole(hole.syntax().text_range()) {
                Some(common::generation::FrozenHoleValue::Type(frozen)) => {
                    return TypeId::thaw(ctxt, &frozen);
                }
                Some(common::generation::FrozenHoleValue::Code(
                    code @ common::generation::FrozenCode::Template {
                        kind: common::generation::FrozenCodeKind::Ty,
                        ..
                    },
                )) if !hole.is_spread() => {
                    let mut types = Vec::new();
                    Self::lower_ty_list_code(ctxt, &code, hole.syntax().text_range(), &mut types);
                    match types.pop() {
                        Some((ty, _)) => return ty,
                        None => TypeKind::Path(Partial::Absent),
                    }
                }
                _ => {
                    ctxt.record_generation_error(
                        hole.syntax().text_range(),
                        "type quotation hole requires a core::meta::Type splice or a Code<Ty> splice",
                    );
                    TypeKind::Path(Partial::Absent)
                }
            },

            ast::TypeKind::Ptr(ty) => {
                let inner = Self::lower_ast_partial(ctxt, ty.inner());
                if ty.star2().is_some() {
                    let inner = Partial::Present(TypeId::new(ctxt.db(), TypeKind::Ptr(inner)));
                    TypeKind::Ptr(inner)
                } else {
                    TypeKind::Ptr(inner)
                }
            }

            ast::TypeKind::Mode(ty) => {
                let mode = match ty.mode() {
                    Some(ast::TypeMode::Mut(_)) => TypeMode::Mut,
                    Some(ast::TypeMode::MaybeMut(_)) => TypeMode::MaybeMut,
                    Some(ast::TypeMode::Ref(_)) => TypeMode::Ref,
                    Some(ast::TypeMode::Own(_)) => TypeMode::Own,
                    None => TypeMode::Ref,
                };
                let inner = Self::lower_ast_partial(ctxt, ty.inner());
                TypeKind::Mode(mode, inner)
            }

            ast::TypeKind::Path(ty) => match ty.path().map(|path| captured_param(ctxt, &path)) {
                Some(CapturedParam::Argument(frozen)) => return Self::thaw(ctxt, &frozen),
                Some(CapturedParam::Extended) => {
                    ctxt.record_generation_error(
                        ty.syntax().text_range(),
                        "a type parameter of the quotation's function cannot be extended with a path or generic arguments",
                    );
                    TypeKind::Path(Partial::Absent)
                }
                Some(CapturedParam::NotCaptured) | None => {
                    let path = PathId::lower_ast_partial(ctxt, ty.path());
                    TypeKind::Path(path)
                }
            },

            ast::TypeKind::Tuple(ty) => TypeKind::Tuple(TupleTypeId::lower_ast(ctxt, ty)),

            ast::TypeKind::Array(ty) => {
                let elem_ty = Self::lower_ast_partial(ctxt, ty.elem_ty());
                let body = ty
                    .len()
                    .map(|ast| Body::lower_ast_nameless(ctxt, ast))
                    .into();
                TypeKind::Array(elem_ty, body)
            }

            ast::TypeKind::Never(_) => TypeKind::Never,
            ast::TypeKind::TraitFamily(family) => {
                TypeKind::TraitFamily(TraitRefId::lower_ast_partial(ctxt, family.trait_ref()))
            }
        };

        TypeId::new(ctxt.db(), kind)
    }

    pub(super) fn lower_ast_partial(
        ctxt: &mut FileLowerCtxt<'db>,
        ast: Option<ast::Type>,
    ) -> Partial<Self> {
        ast.map(|ast| Self::lower_ast(ctxt, ast)).into()
    }

    /// Lowers one element of a type list into `out`, with where it was written: a
    /// type, or a list splice `${..ts}`, which stands for each type of a
    /// `Code<TyList>`. `index` is the element's index in the list being lowered, or
    /// `None` for an element of a fragment, which is written in the fragment's own
    /// text.
    pub(super) fn lower_list_elem_into(
        ctxt: &mut FileLowerCtxt<'db>,
        elem: ast::Type,
        index: Option<usize>,
        out: &mut Vec<(Self, ElemOrigin<'db>)>,
    ) {
        if let ast::TypeKind::QuoteHole(hole) = elem.kind()
            && hole.is_spread()
        {
            if ctxt.writer_side() {
                // Where the quotation is written a list has no length yet. Among
                // the elements of a tuple it stands as one placeholder; an
                // argument list records it instead and does not call this.
                let origin = match index {
                    Some(index) => ElemOrigin::Written(index),
                    None => ElemOrigin::Spliced(ctxt.generated_member_syntax(elem.syntax())),
                };
                out.push((Self::lower_ast(ctxt, elem), origin));
                return;
            }
            match ctxt.current_hole(hole.syntax().text_range()) {
                Some(common::generation::FrozenHoleValue::Code(code)) => {
                    Self::lower_ty_list_code(ctxt, &code, hole.syntax().text_range(), out);
                }
                _ => ctxt.record_generation_error(
                    hole.syntax().text_range(),
                    "type list splice requires a Code<TyList> splice",
                ),
            }
        } else {
            let origin = match index {
                Some(index) => ElemOrigin::Written(index),
                None => ElemOrigin::Spliced(ctxt.generated_member_syntax(elem.syntax())),
            };
            out.push((Self::lower_ast(ctxt, elem), origin));
        }
    }

    /// Lowers the types of a type fragment or a type list, resolving their names
    /// where the fragment was written.
    fn lower_ty_list_code(
        ctxt: &mut FileLowerCtxt<'db>,
        code: &common::generation::FrozenCode,
        origin_range: parser::TextRange,
        out: &mut Vec<(Self, ElemOrigin<'db>)>,
    ) {
        use common::generation::{FrozenCode, FrozenCodeKind};
        match code {
            FrozenCode::Empty { .. } => {}
            FrozenCode::Concat {
                kind: FrozenCodeKind::TyList,
                parts,
            } => {
                for part in parts {
                    Self::lower_ty_list_code(ctxt, part, origin_range, out);
                }
            }
            FrozenCode::Template {
                kind: FrozenCodeKind::Ty | FrozenCodeKind::TyList,
                quote_file,
                quote_range,
                producer_module,
                producer_block,
                holes,
                captures,
                ..
            } => {
                let (quote, mut frame) = ctxt.resolve_quote_template(
                    quote_file,
                    *quote_range,
                    *producer_module,
                    *producer_block,
                    true,
                    holes.clone(),
                );
                frame.captures = captures.clone();
                ctxt.quote_frames.push(frame);
                if let Some(list) = quote.type_list() {
                    for elem in list {
                        Self::lower_list_elem_into(ctxt, elem, None, out);
                    }
                } else {
                    ctxt.record_generation_error(
                        *quote_range,
                        "type quotation requires `quote type { .. }`",
                    );
                }
                ctxt.quote_frames.pop();
            }
            _ => ctxt.record_generation_error(
                origin_range,
                "type list splice requires a Code<TyList> splice",
            ),
        }
    }
}

/// How a path written in a type fragment relates to the type parameters of the
/// function that wrote the fragment.
enum CapturedParam {
    /// The path is exactly the name of a parameter: it stands for the argument
    /// the function was instantiated with.
    Argument(common::generation::FrozenTy),
    /// The path starts with such a name and continues or has arguments.
    Extended,
    NotCaptured,
}

fn captured_param(ctxt: &FileLowerCtxt<'_>, path: &ast::Path) -> CapturedParam {
    let mut segments = path.clone().into_iter();
    let Some(first) = segments.next() else {
        return CapturedParam::NotCaptured;
    };
    let Some(ast::PathSegmentKind::Ident(ident)) = first.kind() else {
        return CapturedParam::NotCaptured;
    };
    let Some(frame) = ctxt.quote_frames.last() else {
        return CapturedParam::NotCaptured;
    };
    let Some((_, frozen)) = frame.captures.iter().find(|(name, _)| name == ident.text()) else {
        return CapturedParam::NotCaptured;
    };
    if segments.next().is_none() && first.generic_args().is_none() {
        CapturedParam::Argument(frozen.clone())
    } else {
        CapturedParam::Extended
    }
}

impl<'db> TupleTypeId<'db> {
    pub(super) fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::TupleType) -> Self {
        let mut elems = Vec::new();
        for (index, elem) in ast.into_iter().enumerate() {
            TypeId::lower_list_elem_into(ctxt, elem, Some(index), &mut elems);
        }
        let (elem_tys, origins): (Vec<Partial<TypeId<'db>>>, Vec<_>) = elems
            .into_iter()
            .map(|(ty, origin)| (Partial::Present(ty), origin))
            .unzip();
        TupleTypeId::new(ctxt.db(), elem_tys, kept_origins(origins))
    }
}

impl<'db> TraitRefId<'db> {
    pub(super) fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::TraitRef) -> Self {
        let path = match ast.fn_shape() {
            // `Fn(own A, B) -> R` is `Fn<(own A, B), Out = R>`: the parameter
            // list is the shape argument, `-> _` leaves `Out` open, and no
            // result is `()`.
            Some(shape) => shape.name().zip(shape.params()).map(|(name, params)| {
                let db = ctxt.db();
                let params = TupleTypeId::lower_ast(ctxt, params).to_ty(db);
                let mut args = vec![GenericArg::Type(TypeGenericArg {
                    ty: Partial::Present(params),
                })];
                if !shape.infers_ret() {
                    let ret = shape.ret_ty().map_or_else(
                        || TupleTypeId::plain(db, Vec::new()).to_ty(db),
                        |ty| TypeId::lower_ast(ctxt, ty),
                    );
                    args.push(GenericArg::AssocType(AssocTypeGenericArg {
                        name: Partial::Present(IdentId::new(db, "Out".to_string())),
                        mode: None,
                        ty: Partial::Present(ret),
                    }));
                }
                ctxt.builtin_ingot_path(IngotKind::Core, "core")
                    .push_str(db, "functional")
                    .push_str_args(db, name.text(), GenericArgListId::plain(db, args, true))
            }),
            None => ast.path().map(|ast| PathId::lower_ast(ctxt, ast)),
        };
        Self::new(ctxt.db(), Partial::from(path))
    }

    pub(super) fn lower_ast_partial(
        ctxt: &mut FileLowerCtxt<'db>,
        ast: Option<ast::TraitRef>,
    ) -> Partial<Self> {
        ast.map(|ast| Self::lower_ast(ctxt, ast)).into()
    }
}

fn record_param_names<'db>(db: &'db dyn crate::HirDb, item: ItemKind<'db>) -> Vec<IdentId<'db>> {
    let params = match item {
        ItemKind::Struct(s) => s.generic_params(db),
        ItemKind::Enum(e) => e.generic_params(db),
        _ => return Vec::new(),
    };
    params
        .data(db)
        .iter()
        .filter_map(|p| p.name().to_opt())
        .collect()
}

fn bind_path_to_scope<'db>(
    db: &'db dyn crate::HirDb,
    path: PathId<'db>,
    scope: AuthoredScope<'db>,
    param_names: &[IdentId<'db>],
) -> PathId<'db> {
    let parent = path
        .parent(db)
        .map(|p| bind_path_to_scope(db, p, scope, param_names));
    match path.kind(db) {
        PathKind::Ident {
            ident,
            generic_args,
        } => {
            let generic_args = bind_generic_arg_list_to_scope(db, generic_args, scope, param_names);
            if parent.is_none()
                && let Partial::Present(ident_id) = ident
            {
                if ident_id.is_ingot(db) {
                    return PathId::new(
                        db,
                        PathKind::BoundIngot {
                            scope,
                            display: ident_id,
                        },
                        None,
                    );
                }
                if !ident_id.is_self_ty(db) && !param_names.contains(&ident_id) {
                    let display = PathId::new(
                        db,
                        PathKind::Ident {
                            ident,
                            generic_args,
                        },
                        None,
                    );
                    return PathId::new(
                        db,
                        PathKind::InScope {
                            scope,
                            local_ident: Some(ident_id),
                            display,
                        },
                        None,
                    );
                }
            }
            PathId::intern(
                db,
                PathKind::Ident {
                    ident,
                    generic_args,
                },
                parent,
                path.local_quote_origin(db),
            )
        }
        PathKind::QualifiedType { type_, trait_ } => {
            let type_ = bind_type_to_scope_with_params(db, type_, scope, param_names);
            let trait_ = bind_trait_ref_to_scope(db, trait_, scope, param_names);
            PathId::new(db, PathKind::QualifiedType { type_, trait_ }, parent)
        }
        PathKind::BoundIngot { scope, display } => {
            PathId::new(db, PathKind::BoundIngot { scope, display }, parent)
        }
        PathKind::BoundItem {
            item: bound_item,
            display,
        } => {
            let generic_args =
                bind_generic_arg_list_to_scope(db, display.generic_args(db), scope, param_names);
            let display = display
                .with_generic_args(db, generic_args)
                .unwrap_or(display);
            PathId::new(
                db,
                PathKind::BoundItem {
                    item: bound_item,
                    display,
                },
                parent,
            )
        }
        PathKind::InScope {
            scope: existing_scope,
            local_ident,
            display,
        } => {
            let generic_args =
                bind_generic_arg_list_to_scope(db, display.generic_args(db), scope, param_names);
            let display = display
                .with_generic_args(db, generic_args)
                .unwrap_or(display);
            PathId::new(
                db,
                PathKind::InScope {
                    scope: existing_scope,
                    local_ident,
                    display,
                },
                parent,
            )
        }
    }
}

fn bind_generic_arg_list_to_scope<'db>(
    db: &'db dyn crate::HirDb,
    args: GenericArgListId<'db>,
    scope: AuthoredScope<'db>,
    param_names: &[IdentId<'db>],
) -> GenericArgListId<'db> {
    if !args.is_given(db) && args.data(db).is_empty() {
        return args;
    }
    let new_args: Vec<_> = args
        .data(db)
        .iter()
        .map(|arg| match arg {
            GenericArg::Type(ty_arg) => GenericArg::Type(TypeGenericArg {
                ty: ty_arg
                    .ty
                    .to_opt()
                    .map(|t| bind_type_to_scope_with_params(db, t, scope, param_names))
                    .into(),
            }),
            GenericArg::Const(c) => GenericArg::Const(ConstGenericArg { value: c.value }),
            GenericArg::Mode(mode) => GenericArg::Mode(*mode),
            GenericArg::AssocType(assoc) => GenericArg::AssocType(AssocTypeGenericArg {
                name: assoc.name,
                mode: assoc.mode,
                ty: assoc
                    .ty
                    .to_opt()
                    .map(|t| bind_type_to_scope_with_params(db, t, scope, param_names))
                    .into(),
            }),
            GenericArg::Infer => GenericArg::Infer,
        })
        .collect();
    GenericArgListId::new(
        db,
        new_args,
        args.is_given(db),
        args.lists(db).clone(),
        args.origins(db).clone(),
    )
}

fn bind_trait_ref_to_scope<'db>(
    db: &'db dyn crate::HirDb,
    trait_ref: TraitRefId<'db>,
    scope: AuthoredScope<'db>,
    param_names: &[IdentId<'db>],
) -> TraitRefId<'db> {
    let path: Partial<PathId<'db>> = trait_ref
        .path(db)
        .to_opt()
        .map(|p| bind_path_to_scope(db, p, scope, param_names))
        .into();
    TraitRefId::new(db, path)
}

/// A record field's declared type as a type splice copies it, bound after
/// lowering: its names in the record's scope, the record's generic parameters
/// left to the use site. Anonymous constant bodies stay in the field's record,
/// and type lowering reads them there with the record's parameters named where
/// the type is spliced (`ty_lower::lower_opt_const_body`).
pub(crate) fn bind_type_to_scope<'db>(
    db: &'db dyn crate::HirDb,
    ty: TypeId<'db>,
    scope: AuthoredScope<'db>,
    item: ItemKind<'db>,
) -> TypeId<'db> {
    let param_names = record_param_names(db, item);
    bind_type_to_scope_with_params(db, ty, scope, &param_names)
}

fn bind_type_to_scope_with_params<'db>(
    db: &'db dyn crate::HirDb,
    ty: TypeId<'db>,
    scope: AuthoredScope<'db>,
    param_names: &[IdentId<'db>],
) -> TypeId<'db> {
    let kind = match ty.data(db).clone() {
        TypeKind::Ptr(inner) => TypeKind::Ptr(
            inner
                .to_opt()
                .map(|t| bind_type_to_scope_with_params(db, t, scope, param_names))
                .into(),
        ),
        TypeKind::Mode(mode, inner) => TypeKind::Mode(
            mode,
            inner
                .to_opt()
                .map(|t| bind_type_to_scope_with_params(db, t, scope, param_names))
                .into(),
        ),
        TypeKind::Path(path) => TypeKind::Path(
            path.to_opt()
                .map(|p| bind_path_to_scope(db, p, scope, param_names))
                .into(),
        ),
        TypeKind::Tuple(tuple_id) => {
            let elems: Vec<Partial<TypeId<'db>>> = tuple_id
                .data(db)
                .iter()
                .map(|elem| {
                    elem.to_opt()
                        .map(|t| bind_type_to_scope_with_params(db, t, scope, param_names))
                        .into()
                })
                .collect();
            TypeKind::Tuple(TupleTypeId::new(db, elems, tuple_id.origins(db).clone()))
        }
        TypeKind::Array(elem, len) => TypeKind::Array(
            elem.to_opt()
                .map(|t| bind_type_to_scope_with_params(db, t, scope, param_names))
                .into(),
            len,
        ),
        TypeKind::Primitive(p, args) => TypeKind::Primitive(
            p,
            bind_generic_arg_list_to_scope(db, args, scope, param_names),
        ),
        TypeKind::Never => TypeKind::Never,
        TypeKind::TraitFamily(tr) => TypeKind::TraitFamily(
            tr.to_opt()
                .map(|tr| bind_trait_ref_to_scope(db, tr, scope, param_names))
                .into(),
        ),
        // Already bound in its record's declaration.
        TypeKind::AuthoredField(field) => TypeKind::AuthoredField(field),
        TypeKind::QuotePlaceholder(name, role) => TypeKind::QuotePlaceholder(name, role),
    };
    TypeId::new(db, kind)
}

impl<'db> TypeId<'db> {
    /// A frozen type rebound in the active stage by the same declarations,
    /// never by name lookup at the place it is spliced.
    pub(super) fn thaw(
        ctxt: &mut FileLowerCtxt<'db>,
        frozen: &common::generation::FrozenTy,
    ) -> Self {
        use common::generation::FrozenTy;
        let db = ctxt.db();
        let kind = match frozen {
            FrozenTy::Declared { decl, args, .. } => {
                let record = ctxt.authored_record_at(&decl.file, decl.range);
                let generic_args = match args {
                    Some(args) => GenericArgListId::thaw(ctxt, args),
                    None => {
                        let params: Vec<_> = record
                            .generic_params()
                            .into_iter()
                            .flatten()
                            .map(|param| {
                                let name = match param.kind() {
                                    ast::GenericParamKind::Type(p) => p.name(),
                                    ast::GenericParamKind::Const(p) => p.name(),
                                    ast::GenericParamKind::Shape(p) => p.name(),
                                }
                                .map(|name| IdentId::new(db, name.text().to_string()));
                                (
                                    name,
                                    matches!(param.kind(), ast::GenericParamKind::Const(_)),
                                )
                            })
                            .collect();
                        if params.is_empty() {
                            GenericArgListId::none(db)
                        } else {
                            let args: Vec<_> = params
                                .into_iter()
                                .map(|(name, is_const)| {
                                    if is_const {
                                        GenericArg::Const(ConstGenericArg {
                                            value: name
                                                .map(|name| {
                                                    Body::lower_const_param_name(ctxt, name)
                                                })
                                                .into(),
                                        })
                                    } else {
                                        let ty = name.map(|ident| {
                                            TypeId::new(
                                                db,
                                                TypeKind::Path(Partial::Present(
                                                    PathId::from_ident(db, ident),
                                                )),
                                            )
                                        });
                                        GenericArg::Type(TypeGenericArg { ty: ty.into() })
                                    }
                                })
                                .collect();
                            GenericArgListId::plain(db, args, true)
                        }
                    }
                };
                TypeKind::Path(Partial::Present(record.path(db, generic_args)))
            }
            FrozenTy::AuthoredField {
                decl,
                variant_index,
                field_index,
                ..
            } => {
                let record = ctxt.authored_record_at(&decl.file, decl.range);
                if record.field_has_type(*variant_index, *field_index) {
                    TypeKind::AuthoredField(AuthoredFieldType::new(
                        db,
                        record.scope,
                        *variant_index,
                        *field_index,
                    ))
                } else {
                    ctxt.record_generation_error(
                        ctxt.quote_frames
                            .last()
                            .map_or_else(|| parser::TextRange::empty(0.into()), |f| f.quote_range),
                        "invalid field type splice",
                    );
                    TypeKind::Path(Partial::Absent)
                }
            }
            FrozenTy::Primitive { name, args } => {
                let primitive =
                    crate::hir_def::prim_ty::PrimTy::from_name(db, IdentId::new(db, name.clone()))
                        .expect("validated frozen primitive");
                TypeKind::Primitive(primitive, GenericArgListId::thaw(ctxt, args))
            }
            FrozenTy::Tuple(elems) => {
                let elems = elems
                    .iter()
                    .map(|elem| Partial::Present(Self::thaw(ctxt, elem)))
                    .collect::<Vec<_>>();
                TypeKind::Tuple(TupleTypeId::plain(db, elems))
            }
            FrozenTy::Array { elem, len } => TypeKind::Array(
                Partial::Present(Self::thaw(ctxt, elem)),
                Partial::Present(Body::thaw_const(ctxt, len)),
            ),
            FrozenTy::Ptr(pointee) => TypeKind::Ptr(Partial::Present(Self::thaw(ctxt, pointee))),
            FrozenTy::Never => TypeKind::Never,
            FrozenTy::HeaderParam(index) => TypeKind::Path(ctxt.header_param_path(*index)),
            FrozenTy::AssocTy {
                self_ty,
                trait_decl,
                trait_args,
                name,
            } => {
                let type_ = Self::thaw(ctxt, self_ty);
                let trait_args = GenericArgListId::thaw(ctxt, trait_args);
                let trait_path = ctxt.authored_trait_path(trait_decl, trait_args);
                let trait_ = TraitRefId::new(db, Partial::Present(trait_path));
                let path = PathId::new(db, PathKind::QualifiedType { type_, trait_ }, None)
                    .push_ident(db, IdentId::new(db, name.clone()));
                TypeKind::Path(Partial::Present(path))
            }
        };
        Self::new(db, kind)
    }
}

impl<'db> GenericArgListId<'db> {
    pub(super) fn thaw(
        ctxt: &mut FileLowerCtxt<'db>,
        args: &[common::generation::FrozenGenericArg],
    ) -> Self {
        use common::generation::FrozenGenericArg;
        let db = ctxt.db();
        if args.is_empty() {
            return Self::none(db);
        }
        let args = args
            .iter()
            .map(|arg| match arg {
                FrozenGenericArg::Type(ty) => GenericArg::Type(TypeGenericArg {
                    ty: Partial::Present(TypeId::thaw(ctxt, ty)),
                }),
                FrozenGenericArg::Const(value) => GenericArg::Const(ConstGenericArg {
                    value: Partial::Present(Body::thaw_const(ctxt, value)),
                }),
            })
            .collect::<Vec<_>>();
        Self::plain(db, args, true)
    }
}

impl<'db> Body<'db> {
    fn thaw_const(ctxt: &mut FileLowerCtxt<'db>, frozen: &common::generation::FrozenConst) -> Self {
        use common::generation::FrozenConst;
        match frozen {
            FrozenConst::Value(value) => Self::lower_frozen_scalar(ctxt, value),
            FrozenConst::HeaderParam(index) => {
                let path = ctxt.header_param_path(*index);
                Self::lower_bound_path(ctxt, path)
            }
        }
    }
}

/// Whether `ast` is a path that starts with `Self`, which names the destination.
pub(crate) fn starts_with_self(ast: &ast::Type) -> bool {
    let ast::TypeKind::Path(path) = ast.kind() else {
        return false;
    };
    path.path()
        .and_then(|path| path.segments().next())
        .is_some_and(|segment| matches!(segment.kind(), Some(ast::PathSegmentKind::SelfTy(_))))
}
