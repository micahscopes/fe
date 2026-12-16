use parser::ast::{self, prelude::*};

use super::body::{BodyCtxt, open_name_binders};
use crate::{
    hir_def::{GenericArgListId, IdentId, LitKind, Partial, PathId, PathKind, pat::*},
    span::HirOrigin,
};

impl<'db> Pat<'db> {
    pub(super) fn lower_ast(ctxt: &mut BodyCtxt<'_, 'db>, ast: ast::Pat) -> PatId {
        let pat = match &ast.kind() {
            ast::PatKind::QuoteHole(hole) => {
                use common::generation::{FrozenHoleValue, FrozenScalar};
                match ctxt.f_ctxt.current_hole(hole.syntax().text_range()) {
                    Some(FrozenHoleValue::Code(code)) => {
                        return Self::lower_code(ctxt, &code, &ast);
                    }
                    Some(FrozenHoleValue::Scalar(FrozenScalar::Bool(value))) => {
                        Pat::Lit(Partial::Present(LitKind::Bool(value)))
                    }
                    Some(FrozenHoleValue::Scalar(FrozenScalar::Int {
                        negative: false,
                        bytes,
                        ..
                    })) => {
                        let integer = crate::hir_def::IntegerId::new(
                            ctxt.f_ctxt.db(),
                            num_bigint::BigUint::from_bytes_be(&bytes),
                        );
                        Pat::Lit(Partial::Present(LitKind::Int(integer)))
                    }
                    _ => {
                        ctxt.f_ctxt.record_generation_error(
                            hole.syntax().text_range(),
                            "pattern quotation hole requires Code<Pat> or literal splice",
                        );
                        return ctxt.push_missing_pat();
                    }
                }
            }

            ast::PatKind::WildCard(_) => Pat::WildCard,

            ast::PatKind::Rest(_) => Pat::Rest,

            ast::PatKind::Lit(lit_pat) => {
                let lit_kind = lit_pat
                    .lit()
                    .and_then(|lit| LitKind::lower_ast(ctxt.f_ctxt, lit))
                    .into();
                Pat::Lit(lit_kind)
            }

            ast::PatKind::Tuple(tup) => {
                let elems = match tup.elems() {
                    Some(elems) => elems.iter().map(|pat| Pat::lower_ast(ctxt, pat)).collect(),
                    None => vec![],
                };
                Pat::Tuple(elems)
            }

            ast::PatKind::Path(path_ast) => {
                let marker = if path_ast.mut_token().is_some() {
                    BindingMarker::Mut
                } else if path_ast.maybe_mut_token().is_some() {
                    BindingMarker::MaybeMut
                } else if path_ast.ref_token().is_some() {
                    BindingMarker::Ref
                } else if path_ast.var_token().is_some() {
                    BindingMarker::Var
                } else {
                    BindingMarker::Plain
                };
                let path = PathId::lower_ast_partial(ctxt.f_ctxt, path_ast.path());
                let pat_id = ctxt.push_pat(Pat::Path(path, marker), HirOrigin::raw(&ast));
                ctxt.record_path_pat_binder(path, marker, pat_id);
                return pat_id;
            }

            ast::PatKind::PathTuple(path_tup) => {
                let path = PathId::lower_ast_partial(ctxt.f_ctxt, path_tup.path());
                let elems = match path_tup.elems() {
                    Some(elems) => elems.iter().map(|pat| Pat::lower_ast(ctxt, pat)).collect(),
                    None => vec![],
                };
                Pat::PathTuple(path, elems)
            }

            ast::PatKind::Record(record) => {
                let path = PathId::lower_ast_partial(ctxt.f_ctxt, record.path());
                let fields = ctxt.lower_record_pat_fields(record.fields());
                Pat::Record(path, fields)
            }

            ast::PatKind::Or(or) => {
                let lhs = Self::lower_ast_opt(ctxt, or.lhs());
                let rhs = Self::lower_ast_opt(ctxt, or.rhs());
                Pat::Or(lhs, rhs)
            }
        };

        ctxt.push_pat(pat, HirOrigin::raw(&ast))
    }

    /// Lowers the pattern of a `let`, or of a `var` that marks its name
    /// `var`; so does `let mut x`, which the parser reports.
    pub(super) fn lower_let_ast(
        ctxt: &mut BodyCtxt<'_, 'db>,
        ast: Option<ast::Pat>,
        is_var: bool,
    ) -> PatId {
        let Some(ast) = ast else {
            return ctxt.push_missing_pat();
        };
        use common::generation::{FrozenCode, FrozenHoleValue, ScopedBindingKind};
        if let ast::PatKind::QuoteHole(hole) = ast.kind()
            && let Some(FrozenHoleValue::Code(FrozenCode::ScopedBinding {
                binder: ScopedBindingKind::Local,
                depth,
                label,
                declaration: true,
            })) = ctxt.f_ctxt.current_hole(hole.syntax().text_range())
        {
            let Some(name) = ctxt.f_ctxt.lower_local_binding(
                depth,
                &label.spelling,
                ctxt.id,
                true,
                hole.syntax().text_range(),
            ) else {
                return ctxt.push_missing_pat();
            };
            let path = PathId::from_ident(ctxt.f_ctxt.db(), name);
            ctxt.record_local_binder(name, None);
            let marker = if is_var {
                BindingMarker::Var
            } else {
                BindingMarker::Plain
            };
            return ctxt.push_pat(
                Pat::Path(Partial::Present(path), marker),
                HirOrigin::raw(&ast),
            );
        }
        if is_var && let ast::PatKind::QuoteHole(hole) = ast.kind() {
            ctxt.f_ctxt.record_generation_error(
                hole.syntax().text_range(),
                "quoted `var` pattern requires a scoped local binding",
            );
            return ctxt.push_missing_pat();
        }
        if let ast::PatKind::Path(path_ast) = ast.kind()
            && (is_var || path_ast.mut_token().is_some())
        {
            let path = PathId::lower_ast_partial(ctxt.f_ctxt, path_ast.path());
            if let Partial::Present(path_id) = path {
                let db = ctxt.f_ctxt.db();
                if path_id.parent(db).is_none()
                    && path_id.generic_args(db).is_empty(db)
                    && let Some(local_ident) = path_id.local_ident(db)
                {
                    ctxt.record_local_binder(local_ident, path_id.ident(db).to_opt());
                }
            }
            return ctxt.push_pat(Pat::Path(path, BindingMarker::Var), HirOrigin::raw(&ast));
        }
        Pat::lower_ast(ctxt, ast)
    }

    pub(super) fn lower_ast_opt(ctxt: &mut BodyCtxt<'_, 'db>, ast: Option<ast::Pat>) -> PatId {
        if let Some(ast) = ast {
            Pat::lower_ast(ctxt, ast)
        } else {
            ctxt.push_missing_pat()
        }
    }

    pub(super) fn lower_code(
        ctxt: &mut BodyCtxt<'_, 'db>,
        code: &common::generation::FrozenCode,
        origin_ast: &ast::Pat,
    ) -> PatId {
        use common::generation::{FrozenCode, FrozenCodeKind, FrozenDeclKind, FrozenTy};
        let db = ctxt.f_ctxt.db();
        match code {
            FrozenCode::ScopedBinding {
                binder: common::generation::ScopedBindingKind::Receiver,
                depth,
                label,
                declaration: true,
            } => {
                match ctxt.f_ctxt.lower_receiver_binding(
                    *depth,
                    &label.spelling,
                    true,
                    ctxt.receiver_site.map(|pattern| (ctxt.id, pattern)),
                    origin_ast.syntax().text_range(),
                ) {
                    Some(name) => ctxt.push_pat(
                        Pat::Path(
                            Partial::Present(PathId::from_ident(db, name)),
                            BindingMarker::Plain,
                        ),
                        HirOrigin::raw(origin_ast),
                    ),
                    None => ctxt.push_missing_pat(),
                }
            }
            FrozenCode::TypePat { ty, slot } => match ty {
                FrozenTy::Tuple(elems) => {
                    let pats = (0..elems.len())
                        .map(|index| Self::push_field_binding_pat(ctxt, *slot, index, origin_ast))
                        .collect();
                    Self::push_reflected_pattern(ctxt, Pat::Tuple(pats), *slot, origin_ast)
                }
                FrozenTy::Declared {
                    kind: FrozenDeclKind::Struct,
                    decl,
                    args,
                } => {
                    let Some(record) = ctxt.f_ctxt.frozen_record(decl, FrozenDeclKind::Struct)
                    else {
                        return ctxt.push_missing_pat();
                    };
                    let generic_args = args.as_deref().map_or_else(
                        || GenericArgListId::none(db),
                        |args| GenericArgListId::thaw(ctxt.f_ctxt, args),
                    );
                    let path = record.path(db, generic_args);
                    if record.is_tuple_struct(db) {
                        let count = record.field_count(db, None).unwrap_or(0);
                        let pats = (0..count)
                            .map(|index| {
                                Self::push_field_binding_pat(ctxt, *slot, index, origin_ast)
                            })
                            .collect();
                        Self::push_reflected_pattern(
                            ctxt,
                            Pat::PathTuple(Partial::Present(path), pats),
                            *slot,
                            origin_ast,
                        )
                    } else {
                        let labels = record.field_labels(db, None).unwrap_or_default();
                        let fields = labels
                            .into_iter()
                            .enumerate()
                            .map(|(index, label)| {
                                let pat =
                                    Self::push_field_binding_pat(ctxt, *slot, index, origin_ast);
                                RecordPatField { label, pat }
                            })
                            .collect();
                        Self::push_reflected_pattern(
                            ctxt,
                            Pat::Record(Partial::Present(path), fields),
                            *slot,
                            origin_ast,
                        )
                    }
                }
                _ => {
                    ctxt.f_ctxt.record_generation_error(
                        origin_ast.syntax().text_range(),
                        "type pattern requires a struct or tuple type",
                    );
                    ctxt.push_missing_pat()
                }
            },
            FrozenCode::VariantPat { variant, slot } => {
                let Some(record) = ctxt
                    .f_ctxt
                    .frozen_record(&variant.decl, FrozenDeclKind::Enum)
                else {
                    return ctxt.push_missing_pat();
                };
                let generic_args = variant.args.as_deref().map_or_else(
                    || GenericArgListId::none(db),
                    |args| GenericArgListId::thaw(ctxt.f_ctxt, args),
                );
                let enum_path = record.path(db, generic_args);
                let variant_name = record.variant_name(db, variant.variant_index);
                let variant_path = PathId::new(
                    db,
                    PathKind::Ident {
                        ident: variant_name,
                        generic_args: GenericArgListId::none(db),
                    },
                    Some(enum_path),
                );
                match record.variant_shape(db, variant.variant_index) {
                    Some(super::RecordVariantShape::Unit) => Self::push_reflected_pattern(
                        ctxt,
                        Pat::Path(Partial::Present(variant_path), BindingMarker::Plain),
                        *slot,
                        origin_ast,
                    ),
                    Some(super::RecordVariantShape::Tuple(count)) => {
                        let pats = (0..count)
                            .map(|index| {
                                Self::push_field_binding_pat(ctxt, *slot, index, origin_ast)
                            })
                            .collect();
                        Self::push_reflected_pattern(
                            ctxt,
                            Pat::PathTuple(Partial::Present(variant_path), pats),
                            *slot,
                            origin_ast,
                        )
                    }
                    Some(super::RecordVariantShape::Record) => {
                        let labels = record
                            .field_labels(db, Some(variant.variant_index))
                            .unwrap_or_default();
                        let fields = labels
                            .into_iter()
                            .enumerate()
                            .map(|(index, label)| {
                                let pat =
                                    Self::push_field_binding_pat(ctxt, *slot, index, origin_ast);
                                RecordPatField { label, pat }
                            })
                            .collect();
                        Self::push_reflected_pattern(
                            ctxt,
                            Pat::Record(Partial::Present(variant_path), fields),
                            *slot,
                            origin_ast,
                        )
                    }
                    None => {
                        ctxt.f_ctxt.record_generation_error(
                            origin_ast.syntax().text_range(),
                            "invalid enum variant pattern splice",
                        );
                        ctxt.push_missing_pat()
                    }
                }
            }
            FrozenCode::Template {
                kind: FrozenCodeKind::Pat,
                quote_file,
                quote_range,
                producer_module,
                producer_block,
                holes,
                ..
            } => {
                let (quote, frame) = ctxt.f_ctxt.resolve_quote_template(
                    quote_file,
                    *quote_range,
                    *producer_module,
                    *producer_block,
                    true,
                    holes.clone(),
                );
                let quote_file_handle = frame.quote_top_mod.file(db);
                let saved_local_len = ctxt.local_binders.len();
                let parent_open_names: rustc_hash::FxHashSet<String> = ctxt
                    .f_ctxt
                    .quote_frames
                    .last()
                    .map(|parent| {
                        parent
                            .open_names
                            .iter()
                            .map(|(name, _)| name.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                let open_checks: Vec<_> = frame
                    .open_names
                    .iter()
                    .map(|(name, range)| (name.clone(), *range, IdentId::new(db, name.clone())))
                    .collect();
                ctxt.f_ctxt.quote_frames.push(frame);
                let pat_id = if let Some(pat) = quote.pattern() {
                    Self::lower_ast(ctxt, pat)
                } else if let Some(block) = quote.body()
                    && block.items().next().is_none()
                    && block.stmts().count() == 1
                    && let Some(stmt) = block.stmts().next()
                    && let ast::StmtKind::Expr(expr_stmt) = stmt.kind()
                    && let Some(expr) = expr_stmt.expr()
                {
                    Self::lower_expr_as_pat(ctxt, expr, origin_ast)
                } else {
                    ctxt.f_ctxt.record_generation_error(
                        *quote_range,
                        "pattern quotation requires a pattern",
                    );
                    ctxt.push_missing_pat()
                };
                ctxt.f_ctxt.quote_frames.pop();
                for (name, range, target_ident) in open_checks {
                    let bound_before =
                        open_name_binders(&ctxt.local_binders[..saved_local_len], target_ident);
                    let bound_by_pat = parent_open_names
                        .contains(&name)
                        .then(|| {
                            open_name_binders(&ctxt.local_binders[saved_local_len..], target_ident)
                        })
                        .flatten();
                    // A certain binder on either side settles it; otherwise
                    // any of the bare names on both sides may bind.
                    let binding = match (bound_before, bound_by_pat) {
                        (Some(before), Some(by_pat)) if before.is_empty() || by_pat.is_empty() => {
                            Some(Vec::new())
                        }
                        (Some(before), Some(by_pat)) => {
                            Some(by_pat.into_iter().chain(before).collect())
                        }
                        (binding, None) | (None, binding) => binding,
                    };
                    ctxt.check_open_name(
                        binding,
                        &name,
                        quote_file_handle,
                        range,
                        format!("quoted open name `{name}` has no enclosing binder"),
                    );
                }
                pat_id
            }
            _ => {
                ctxt.f_ctxt.record_generation_error(
                    origin_ast.syntax().text_range(),
                    "pattern quotation hole requires Code<Pat> splice",
                );
                ctxt.push_missing_pat()
            }
        }
    }

    fn push_reflected_pattern(
        ctxt: &mut BodyCtxt<'_, 'db>,
        pattern: Self,
        slot: usize,
        origin_ast: &ast::Pat,
    ) -> PatId {
        let fields: Vec<_> = match &pattern {
            Pat::Tuple(fields) | Pat::PathTuple(_, fields) => fields.clone(),
            Pat::Record(_, fields) => fields.iter().map(|field| field.pat).collect(),
            Pat::Path(..) => Vec::new(),
            _ => unreachable!("reflected destructuring has a constructor pattern"),
        };
        let parent = ctxt.push_pat(pattern, HirOrigin::raw(origin_ast));
        ctxt.record_reflected_slot(slot, parent);
        for (index, field) in fields.into_iter().enumerate() {
            ctxt.reflected_fields
                .bindings
                .insert(field, (parent, index));
        }
        parent
    }

    fn push_field_binding_pat(
        ctxt: &mut BodyCtxt<'_, 'db>,
        slot: usize,
        field_index: usize,
        origin_ast: &ast::Pat,
    ) -> PatId {
        let db = ctxt.f_ctxt.db();
        let ident = super::field_binding_ident(db, slot, field_index);
        ctxt.record_local_binder(ident, None);
        ctxt.push_pat(
            Pat::Path(
                Partial::Present(PathId::from_ident(db, ident)),
                BindingMarker::Ref,
            ),
            HirOrigin::raw(origin_ast),
        )
    }

    fn lower_expr_as_pat(
        ctxt: &mut BodyCtxt<'_, 'db>,
        expr: ast::Expr,
        origin_ast: &ast::Pat,
    ) -> PatId {
        match expr.kind() {
            ast::ExprKind::QuoteHole(hole) => {
                use common::generation::{FrozenHoleValue, FrozenScalar};
                match ctxt.f_ctxt.current_hole(hole.syntax().text_range()) {
                    Some(FrozenHoleValue::Code(code)) => Self::lower_code(ctxt, &code, origin_ast),
                    Some(FrozenHoleValue::Scalar(FrozenScalar::Bool(value))) => ctxt.push_pat(
                        Pat::Lit(Partial::Present(LitKind::Bool(value))),
                        HirOrigin::raw(origin_ast),
                    ),
                    Some(FrozenHoleValue::Scalar(FrozenScalar::Int {
                        negative: false,
                        bytes,
                        ..
                    })) => {
                        let integer = crate::hir_def::IntegerId::new(
                            ctxt.f_ctxt.db(),
                            num_bigint::BigUint::from_bytes_be(&bytes),
                        );
                        ctxt.push_pat(
                            Pat::Lit(Partial::Present(LitKind::Int(integer))),
                            HirOrigin::raw(origin_ast),
                        )
                    }
                    _ => {
                        ctxt.f_ctxt.record_generation_error(
                            hole.syntax().text_range(),
                            "pattern quotation hole requires Code<Pat> or literal splice",
                        );
                        ctxt.push_missing_pat()
                    }
                }
            }
            ast::ExprKind::Paren(paren) => match paren.expr() {
                Some(inner) => Self::lower_expr_as_pat(ctxt, inner, origin_ast),
                None => ctxt.push_missing_pat(),
            },
            ast::ExprKind::Tuple(tup) => {
                let elems = tup
                    .elems()
                    .map(|elem| match elem {
                        Some(elem) => Self::lower_expr_as_pat(ctxt, elem, origin_ast),
                        None => ctxt.push_missing_pat(),
                    })
                    .collect();
                ctxt.push_pat(Pat::Tuple(elems), HirOrigin::raw(origin_ast))
            }
            ast::ExprKind::Path(path_expr) => {
                if path_expr.syntax().text() == "_" {
                    ctxt.push_pat(Pat::WildCard, HirOrigin::raw(origin_ast))
                } else {
                    let path = PathId::lower_ast_partial(ctxt.f_ctxt, path_expr.path());
                    let pat_id = ctxt.push_pat(
                        Pat::Path(path, BindingMarker::Plain),
                        HirOrigin::raw(origin_ast),
                    );
                    ctxt.record_path_pat_binder(path, BindingMarker::Plain, pat_id);
                    pat_id
                }
            }
            ast::ExprKind::Call(call)
                if let Some(callee) = call.callee()
                    && let ast::ExprKind::Path(path_expr) = callee.kind() =>
            {
                let path = PathId::lower_ast_partial(ctxt.f_ctxt, path_expr.path());
                let elems = call
                    .args()
                    .map(|args| {
                        args.into_iter()
                            .map(|arg| match arg.expr() {
                                Some(e) => Self::lower_expr_as_pat(ctxt, e, origin_ast),
                                None => ctxt.push_missing_pat(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                ctxt.push_pat(Pat::PathTuple(path, elems), HirOrigin::raw(origin_ast))
            }
            ast::ExprKind::RecordInit(record_init) => {
                let path = PathId::lower_ast_partial(ctxt.f_ctxt, record_init.path());
                let fields = record_init
                    .fields()
                    .map(|fields| {
                        fields
                            .into_iter()
                            .map(|f| {
                                let range = f.label_hole().map(|hole| hole.syntax().text_range());
                                let pat = match f.expr() {
                                    Some(e) => Self::lower_expr_as_pat(ctxt, e, origin_ast),
                                    None => ctxt.push_missing_pat(),
                                };
                                RecordPatField::lower_label(ctxt, range, f.label(), pat)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                ctxt.push_pat(Pat::Record(path, fields), HirOrigin::raw(origin_ast))
            }
            ast::ExprKind::Lit(lit_expr) => {
                let lit_kind = lit_expr
                    .lit()
                    .and_then(|lit| LitKind::lower_ast(ctxt.f_ctxt, lit))
                    .into();
                ctxt.push_pat(Pat::Lit(lit_kind), HirOrigin::raw(origin_ast))
            }
            // `a | b` parses as the bitwise-or expression; as a pattern it
            // is the alternative of the two.
            ast::ExprKind::Bin(bin)
                if matches!(bin.op(), Some(ast::BinOp::Arith(ast::ArithBinOp::BitOr(_)))) =>
            {
                let lhs = match bin.lhs() {
                    Some(lhs) => Self::lower_expr_as_pat(ctxt, lhs, origin_ast),
                    None => ctxt.push_missing_pat(),
                };
                let rhs = match bin.rhs() {
                    Some(rhs) => Self::lower_expr_as_pat(ctxt, rhs, origin_ast),
                    None => ctxt.push_missing_pat(),
                };
                ctxt.push_pat(Pat::Or(lhs, rhs), HirOrigin::raw(origin_ast))
            }
            _ => {
                ctxt.f_ctxt.record_generation_error(
                    expr.syntax().text_range(),
                    "unsupported pattern syntax in pattern quotation",
                );
                ctxt.push_missing_pat()
            }
        }
    }
}

impl<'db> RecordPatField<'db> {
    pub(super) fn lower_ast(
        ctxt: &mut BodyCtxt<'_, 'db>,
        ast: &ast::RecordPatField,
    ) -> RecordPatField<'db> {
        let range = ast
            .syntax()
            .children()
            .find_map(ast::QuoteHole::cast)
            .map(|hole| hole.syntax().text_range());
        let pat = ast
            .pat()
            .map(|pat| Pat::lower_ast(ctxt, pat))
            .unwrap_or_else(|| ctxt.push_missing_pat());
        Self::lower_label(ctxt, range, ast.name(), pat)
    }

    fn lower_label(
        ctxt: &mut BodyCtxt<'_, 'db>,
        range: Option<parser::TextRange>,
        name: Option<parser::SyntaxToken>,
        pat: PatId,
    ) -> Self {
        let label = if let Some(range) = range {
            let (label, splice) = ctxt.f_ctxt.lower_record_field_label(range);
            if let Some(splice) = splice {
                ctxt.reflected_fields.patterns.insert(pat, splice);
            }
            label
        } else {
            IdentId::lower_token_partial(ctxt.f_ctxt, name)
        };
        Self { label, pat }
    }
}
