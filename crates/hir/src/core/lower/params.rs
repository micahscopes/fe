use parser::{SyntaxKind, ast, ast::prelude::*};

use super::FileLowerCtxt;
use crate::core::hir_def::{
    Body, BodyKind, ElemOrigin, IdentId, Partial, TrackedItemVariant, TypeId, TypeKind, TypeMode,
    params::*, types::kept_origins,
};

impl<'db> GenericArgListId<'db> {
    pub(super) fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::GenericArgList) -> Self {
        let mut args = Vec::new();
        let mut origins = Vec::new();
        let mut lists = Vec::new();
        for (index, arg) in ast.into_iter().enumerate() {
            // `${..ts}` stands for each type of a `Code<TyList>`.
            if let ast::GenericArgKind::Type(type_arg) = arg.kind()
                && let Some(ty) = type_arg.ty()
                && let ast::TypeKind::QuoteHole(hole) = ty.kind()
                && hole.is_spread()
            {
                if ctxt.writer_side() {
                    // Where a quotation is written the list has no length yet: the
                    // list records the splice and what stands before it, instead of
                    // reading the splice as no argument.
                    use parser::ast::prelude::AstNode;
                    let hole = ctxt.writer_hole(hole.syntax().text_range());
                    lists.push((u16::try_from(args.len()).unwrap_or(u16::MAX), hole));
                    continue;
                }
                let mut tys = Vec::new();
                TypeId::lower_list_elem_into(ctxt, ty, Some(index), &mut tys);
                for (ty, origin) in tys {
                    args.push(GenericArg::Type(TypeGenericArg {
                        ty: Partial::Present(ty),
                    }));
                    origins.push(origin);
                }
            } else {
                args.push(GenericArg::lower_ast(ctxt, arg));
                origins.push(ElemOrigin::Written(index));
            }
        }
        Self::new(ctxt.db(), args, true, lists, kept_origins(origins))
    }
    pub(super) fn lower_ast_opt(
        ctxt: &mut FileLowerCtxt<'db>,
        ast: Option<ast::GenericArgList>,
    ) -> Self {
        ast.map(|ast| Self::lower_ast(ctxt, ast))
            .unwrap_or_else(|| Self::none(ctxt.db()))
    }
}

impl<'db> GenericParamListId<'db> {
    pub(super) fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::GenericParamList) -> Self {
        let params = ast
            .into_iter()
            .map(|param| GenericParam::lower_ast(ctxt, param))
            .collect::<Vec<_>>();
        // A generic parameter is a binder of the template that declares it, as a
        // function parameter is, for the open names of the template and of the
        // fragments spliced into it.
        for param in &params {
            if let Partial::Present(name) = param.name() {
                ctxt.record_bound_name(name.data(ctxt.db()));
            }
        }
        Self::new(ctxt.db(), params)
    }

    pub(super) fn lower_ast_opt(
        ctxt: &mut FileLowerCtxt<'db>,
        ast: Option<ast::GenericParamList>,
    ) -> Self {
        ast.map(|ast| Self::lower_ast(ctxt, ast))
            .unwrap_or_else(|| Self::new(ctxt.db(), Vec::new()))
    }
}

/// A `...` where a function takes no variadic arguments, reported while
/// lowering its parameters.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VariadicParamError {
    pub kind: VariadicParamErrorKind,
    pub file: common::file::File,
    pub primary_range: parser::TextRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VariadicParamErrorKind {
    /// In a function that is not `extern`, a closure or a contract's `init`.
    OutsideExtern,
    /// In an `extern` function, before another parameter.
    NotLast,
}

impl<'db> FuncParamListId<'db> {
    /// Lowers the parameters of `ast`, of an `extern` function with
    /// `is_extern`. A `...` stands for no parameter, so the others keep
    /// their positions in `ast`, which name destructured parameters, and a
    /// `...` anywhere but at the end of an `extern` function's is reported.
    pub(super) fn lower_ast(
        ctxt: &mut FileLowerCtxt<'db>,
        ast: ast::FuncParamList,
        is_extern: bool,
    ) -> Self {
        let mut params = Vec::new();
        let mut previous_variadic = None;
        let mut syntax_index = 0;
        super::generated::lower_declaration_elements(
            ctxt,
            ast.syntax(),
            common::generation::FrozenCodeKind::Params,
            &mut |ctxt, param: ast::FuncParam| {
                if let Some((file, primary_range)) = previous_variadic.take() {
                    ctxt.report(VariadicParamError {
                        kind: VariadicParamErrorKind::NotLast,
                        file,
                        primary_range,
                    });
                }
                if let Some(token) = param.variadic_token() {
                    let file = ctxt.syntax_top_mod().file(ctxt.db());
                    let primary_range = token.text_range();
                    if is_extern {
                        previous_variadic = Some((file, primary_range));
                    } else {
                        ctxt.report(VariadicParamError {
                            kind: VariadicParamErrorKind::OutsideExtern,
                            file,
                            primary_range,
                        });
                    }
                } else {
                    use crate::hir_def::scope_graph::DeclarationElement;
                    ctxt.record_declaration_element(
                        DeclarationElement::Param(params.len()),
                        param.syntax(),
                    );
                    params.push(FuncParam::lower_ast(ctxt, param, syntax_index));
                }
                syntax_index += 1;
            },
        );
        Self::new(ctxt.db(), params)
    }
}

impl<'db> WhereClauseId<'db> {
    pub(super) fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::WhereClause) -> Self {
        let mut const_idx = 0;
        let mut predicates = Vec::new();
        Self::lower_ast_into(ctxt, ast, &mut const_idx, &mut predicates, None);
        Self::new(ctxt.db(), predicates)
    }

    fn lower_ast_into(
        ctxt: &mut FileLowerCtxt<'db>,
        ast: ast::WhereClause,
        const_idx: &mut usize,
        out: &mut Vec<WhereClausePredicate<'db>>,
        binders: Option<&rustc_hash::FxHashSet<String>>,
    ) {
        for pred in ast.iter() {
            match pred.kind() {
                ast::WherePredicateKind::Type(pred) => {
                    out.push(WhereClausePredicate::Type(WherePredicate::lower_ast(
                        ctxt, pred,
                    )));
                }
                ast::WherePredicateKind::Const(pred) => {
                    let body = Body::lower_ast_with_variant(
                        ctxt,
                        pred.expr(),
                        None,
                        TrackedItemVariant::WhereConstPredicate(*const_idx as u32),
                        BodyKind::Anonymous,
                    );
                    *const_idx += 1;
                    out.push(WhereClausePredicate::Const(body));
                }
                ast::WherePredicateKind::Hole(hole) => {
                    use parser::ast::prelude::*;
                    if let Some(common::generation::FrozenHoleValue::Code(code)) =
                        ctxt.current_hole(hole.syntax().text_range())
                    {
                        // The generic parameters that enclose this hole in the
                        // template, which a fragment inside a fragment shares.
                        let enclosing;
                        let binders = match binders {
                            Some(binders) => binders,
                            None => {
                                enclosing =
                                    super::path::enclosing_generic_param_names(hole.syntax());
                                &enclosing
                            }
                        };
                        Self::lower_code_into(
                            ctxt,
                            &code,
                            hole.syntax().text_range(),
                            const_idx,
                            out,
                            binders,
                        );
                    } else {
                        ctxt.record_generation_error(
                            hole.syntax().text_range(),
                            "where-clause quotation hole requires Code<Where> splice",
                        );
                    }
                }
            }
        }
    }

    fn lower_code_into(
        ctxt: &mut FileLowerCtxt<'db>,
        code: &common::generation::FrozenCode,
        origin_range: parser::TextRange,
        const_idx: &mut usize,
        out: &mut Vec<WhereClausePredicate<'db>>,
        binders: &rustc_hash::FxHashSet<String>,
    ) {
        use common::generation::{FrozenCode, FrozenCodeKind, FrozenHoleValue};
        use parser::ast::prelude::*;
        match code {
            FrozenCode::Empty { .. } => {}
            FrozenCode::Concat {
                kind: FrozenCodeKind::Where,
                parts,
            } => {
                for part in parts {
                    Self::lower_code_into(ctxt, part, origin_range, const_idx, out, binders);
                }
            }
            FrozenCode::Template {
                kind: FrozenCodeKind::Where,
                quote_file,
                quote_range,
                producer_module,
                producer_block,
                holes,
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
                // An open name is taken from the template that splices the
                // fragment: it must be a generic parameter that encloses the
                // hole, and it names that parameter where the fragment is
                // spliced. No other binder of the template counts.
                for (name, range) in &frame.open_names {
                    if binders.contains(name) {
                        frame.destination_names.insert(name.clone());
                    } else {
                        ctxt.file_scoped_error(
                            frame.quote_top_mod.file(ctxt.db()),
                            *range,
                            format!("quoted open name `{name}` has no enclosing binder"),
                        );
                    }
                }
                ctxt.quote_frames.push(frame);
                if let Some(where_clause) = quote.where_clause().and_then(|w| w.clause()) {
                    Self::lower_ast_into(ctxt, where_clause, const_idx, out, Some(binders));
                } else if let Some(block) = quote.body() {
                    for stmt in block.stmts() {
                        if let ast::StmtKind::Expr(expr_stmt) = stmt.kind()
                            && let Some(expr) = expr_stmt.expr()
                            && let ast::ExprKind::QuoteHole(hole) = expr.kind()
                            && let Some(FrozenHoleValue::Code(nested)) =
                                ctxt.current_hole(hole.syntax().text_range())
                        {
                            Self::lower_code_into(
                                ctxt,
                                &nested,
                                hole.syntax().text_range(),
                                const_idx,
                                out,
                                binders,
                            );
                        } else {
                            ctxt.record_generation_error(
                                stmt.syntax().text_range(),
                                "where-clause quotation requires where predicates",
                            );
                        }
                    }
                } else {
                    ctxt.record_generation_error(
                        *quote_range,
                        "where-clause quotation requires where predicates",
                    );
                }
                ctxt.quote_frames.pop();
            }
            _ => {
                ctxt.record_generation_error(
                    origin_range,
                    "where-clause quotation hole requires Code<Where> splice",
                );
            }
        }
    }

    pub(super) fn lower_ast_opt(
        ctxt: &mut FileLowerCtxt<'db>,
        ast: Option<ast::WhereClause>,
    ) -> Self {
        ast.map(|ast| Self::lower_ast(ctxt, ast))
            .unwrap_or_else(|| Self::new(ctxt.db(), Vec::new()))
    }
}

impl<'db> TypeGenericParam<'db> {
    fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::TypeGenericParam) -> Self {
        let name = ctxt.lower_name(ast.name(), ast.name_hole());
        let bounds = ast
            .bounds()
            .map(|bounds| {
                bounds
                    .into_iter()
                    .map(|bound| TypeBound::lower_ast(ctxt, bound))
                    .collect()
            })
            .unwrap_or_default();
        let default_ty = ast.default_ty().map(|ty| TypeId::lower_ast(ctxt, ty));

        Self {
            name,
            bounds,
            default_ty,
        }
    }
}

impl<'db> ConstGenericParam<'db> {
    fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::ConstGenericParam) -> Self {
        let name = ctxt.lower_name(ast.name(), ast.name_hole());
        let ty = TypeId::lower_ast_partial(ctxt, ast.ty());
        let default = ast
            .default_expr()
            .map(|expr| Body::lower_ast_nameless(ctxt, expr));
        Self { name, ty, default }
    }
}

impl<'db> GenericArg<'db> {
    fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::GenericArg) -> Self {
        match ast.kind() {
            ast::GenericArgKind::Type(type_param) => {
                TypeGenericArg::lower_ast(ctxt, type_param).into()
            }
            ast::GenericArgKind::Const(const_param) => {
                ConstGenericArg::lower_ast(ctxt, const_param).into()
            }
            ast::GenericArgKind::AssocType(assoc_type_param) => {
                AssocTypeGenericArg::lower_ast(ctxt, assoc_type_param).into()
            }
            ast::GenericArgKind::Mode(mode) => Self::Mode(if mode.is_mut() {
                TypeMode::Mut
            } else {
                TypeMode::Ref
            }),
            ast::GenericArgKind::Infer(_) => Self::Infer,
        }
    }
}

impl<'db> TypeGenericArg<'db> {
    fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::TypeGenericArg) -> Self {
        let ty = TypeId::lower_ast_partial(ctxt, ast.ty());
        Self { ty }
    }
}

impl<'db> ConstGenericArg<'db> {
    fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::ConstGenericArg) -> Self {
        let value = ast
            .expr()
            .map(|expr| Body::lower_ast_nameless(ctxt, expr))
            .into();

        Self { value }
    }
}

impl<'db> AssocTypeGenericArg<'db> {
    fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::AssocTypeGenericArg) -> Self {
        let name = ctxt.lower_name(ast.name(), ast.name_hole());
        let mode = ast.mode().map(|mode| {
            if mode.is_mut() {
                TypeMode::Mut
            } else {
                TypeMode::Ref
            }
        });
        let ty = TypeId::lower_ast_partial(ctxt, ast.ty());
        Self { name, mode, ty }
    }
}

impl<'db> GenericParam<'db> {
    fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::GenericParam) -> Self {
        match ast.kind() {
            ast::GenericParamKind::Type(type_param) => {
                TypeGenericParam::lower_ast(ctxt, type_param).into()
            }
            ast::GenericParamKind::Const(const_param) => {
                ConstGenericParam::lower_ast(ctxt, const_param).into()
            }
            // A type parameter of the `shape` kind.
            ast::GenericParamKind::Shape(shape_param) => TypeGenericParam {
                name: ctxt.lower_name(shape_param.name(), shape_param.name_hole()),
                bounds: vec![TypeBound::Kind(Partial::Present(KindBound::Shape))],
                default_ty: None,
            }
            .into(),
        }
    }
}

impl<'db> FuncParam<'db> {
    fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::FuncParam, idx: usize) -> Self {
        let has_mut_token = ast.mut_token().is_some();
        let mut is_mut = has_mut_token || ast.var_token().is_some();
        let is_ref = ast.ref_token().is_some();
        let is_own = ast.own_token().is_some();
        let is_maybe_mut = ast.maybe_mut_token().is_some();
        let is_label_suppressed = ast.is_label_suppressed();
        let name = if ast.spread_token().is_some() {
            Some(FuncParamName::Spread)
        } else if ast.pat().is_some() {
            Some(FuncParamName::Destructured(FuncParamName::destructured(
                ctxt.db(),
                idx,
            )))
        } else if let Some(hole) = ast.name_hole() {
            ctxt.lower_name(None, Some(hole))
                .to_opt()
                .map(FuncParamName::Ident)
        } else {
            ast.name().map(|ast| FuncParamName::lower_ast(ctxt, ast))
        };

        let name_is_self = name.is_some_and(|name| name.is_self(ctxt.db()));
        let self_ty_fallback = name_is_self && ast.ty().is_none();
        let receiver_prefixed_mode = if is_ref {
            Some(TypeMode::Ref)
        } else if is_own {
            Some(TypeMode::Own)
        } else if is_maybe_mut {
            Some(TypeMode::MaybeMut)
        } else {
            None
        };

        let ty = if self_ty_fallback {
            let fallback_self = TypeId::fallback_self_ty(ctxt.db());
            if is_ref {
                is_mut = false;
                Partial::Present(TypeId::new(
                    ctxt.db(),
                    TypeKind::Mode(TypeMode::Ref, Partial::Present(fallback_self)),
                ))
            } else if is_own {
                Partial::Present(TypeId::new(
                    ctxt.db(),
                    TypeKind::Mode(TypeMode::Own, Partial::Present(fallback_self)),
                ))
            } else if is_maybe_mut {
                Partial::Present(TypeId::new(
                    ctxt.db(),
                    TypeKind::Mode(TypeMode::MaybeMut, Partial::Present(fallback_self)),
                ))
            } else if has_mut_token {
                is_mut = false;
                Partial::Present(TypeId::new(
                    ctxt.db(),
                    TypeKind::Mode(TypeMode::Mut, Partial::Present(fallback_self)),
                ))
            } else {
                is_mut = false;
                Partial::Present(fallback_self)
            }
        } else {
            let base_ty = TypeId::lower_ast_partial(ctxt, ast.ty());
            if name_is_self && let Some(mode) = receiver_prefixed_mode {
                base_ty
                    .to_opt()
                    .map(|inner| {
                        TypeId::new(ctxt.db(), TypeKind::Mode(mode, Partial::Present(inner)))
                    })
                    .into()
            } else {
                base_ty
            }
        };

        let mode = match ty.to_opt().map(|ty| ty.data(ctxt.db())) {
            Some(TypeKind::Mode(TypeMode::Own, _)) => FuncParamMode::Own,
            Some(TypeKind::Mode(TypeMode::Mut, _)) => FuncParamMode::Mut,
            _ => FuncParamMode::View,
        };
        // `mut` before a name, which the parser reports, is taken as `var`
        // only where `var` is valid, so it is reported once.
        if has_mut_token && !name_is_self && mode != FuncParamMode::Own {
            is_mut = false;
        }

        Self {
            mode,
            is_mut,
            has_ref_prefix: is_ref,
            has_own_prefix: is_own,
            has_mut_prefix: has_mut_token,
            is_label_suppressed,
            name: name.into(),
            ty,
            self_ty_fallback,
        }
    }
}

impl<'db> WherePredicate<'db> {
    fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::WherePredicate) -> Self {
        let ty = TypeId::lower_ast_partial(ctxt, ast.ty());
        let bounds = ast
            .bounds()
            .map(|bounds| {
                bounds
                    .into_iter()
                    .map(|bound| TypeBound::lower_ast(ctxt, bound))
                    .collect()
            })
            .unwrap_or_default();
        Self { ty, bounds }
    }
}

impl<'db> TypeBound<'db> {
    pub(super) fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::TypeBound) -> Self {
        if let Some(trait_bound) = ast.trait_bound() {
            let mode = match ast.mode_token().map(|token| token.kind()) {
                Some(SyntaxKind::MutKw) => ModeMarker::Mut,
                Some(SyntaxKind::MaybeMutKw) => ModeMarker::MaybeMut,
                _ => ModeMarker::None,
            };
            Self::Trait(TraitRefId::lower_ast(ctxt, trait_bound), mode)
        } else {
            Self::Kind(KindBound::lower_ast_opt(ctxt, ast.kind_bound()))
        }
    }
}

impl KindBound {
    pub(super) fn lower_ast_opt(
        _ctxt: &mut FileLowerCtxt<'_>,
        ast: Option<ast::KindBound>,
    ) -> Partial<Self> {
        let Some(ast) = ast else {
            return Partial::Absent;
        };

        if let Some(abs) = ast.abs() {
            let lhs = KindBound::lower_ast_opt(_ctxt, abs.lhs())
                .to_opt()
                .map(Box::new)
                .into();

            let rhs = KindBound::lower_ast_opt(_ctxt, abs.rhs())
                .to_opt()
                .map(Box::new)
                .into();

            Partial::Present(KindBound::Abs(lhs, rhs))
        } else if let Some(mono) = ast.mono() {
            Partial::Present(if mono.is_constraint() {
                KindBound::Constraint
            } else {
                KindBound::Mono
            })
        } else {
            Partial::Absent
        }
    }
}

impl<'db> FuncParamName<'db> {
    fn lower_ast(ctxt: &mut FileLowerCtxt<'db>, ast: ast::FuncParamName) -> Self {
        match ast {
            ast::FuncParamName::Ident(name) => {
                FuncParamName::Ident(IdentId::lower_token(ctxt, name))
            }
            ast::FuncParamName::SelfParam(_) => FuncParamName::Ident(IdentId::make_self(ctxt.db())),
            ast::FuncParamName::Underscore(_) => FuncParamName::Underscore,
        }
    }
}
