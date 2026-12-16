use common::ingot::IngotKind;
use parser::ast::{self, SyntaxNodePtr, prelude::*};

use super::body::BodyCtxt;
use crate::{
    hir_def::{
        BindingMarker, Body, FuncParamListId, FuncParamName, GenericArgListId, IdentId, IntegerId,
        ItemKind, LitKind, Partial, Pat, PathId, PathKind, Stmt, StmtId, StringId, TypeId,
        TypeKind, expr::*,
    },
    span::HirOrigin,
};

impl<'db> Expr<'db> {
    pub(super) fn lower_ast(ctxt: &mut BodyCtxt<'_, 'db>, ast: ast::Expr) -> ExprId {
        let expr = match ast.kind() {
            ast::ExprKind::Quote(quote) => {
                let holes = crate::core::meta::quote_holes(&quote)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|hole| Self::push_to_body_opt(ctxt, hole.value()))
                    .collect();
                let types = Self::lower_quote_types(ctxt, &quote);
                Self::ItemQuote(holes, types)
            }
            ast::ExprKind::QuoteHole(_) if ctxt.f_ctxt.writer_side() => {
                // A const expression inside the written type template has no
                // splice value until the template is instantiated.
                return ctxt.push_invalid_expr(HirOrigin::raw(&ast));
            }
            ast::ExprKind::QuoteHole(hole) => {
                use common::generation::{FrozenHoleValue, FrozenScalar};
                match ctxt.f_ctxt.current_hole(hole.syntax().text_range()) {
                    Some(FrozenHoleValue::Scalar(FrozenScalar::Bool(value))) => {
                        Self::Lit(LitKind::Bool(value))
                    }
                    Some(FrozenHoleValue::Scalar(FrozenScalar::Int {
                        negative,
                        bytes,
                        primitive,
                    })) => {
                        let integer = IntegerId::new(
                            ctxt.f_ctxt.db(),
                            num_bigint::BigUint::from_bytes_be(&bytes),
                        );
                        let mut value =
                            ctxt.push_expr(Self::Lit(LitKind::Int(integer)), HirOrigin::raw(&ast));
                        if negative {
                            value =
                                ctxt.push_expr(Self::Un(value, UnOp::Minus), HirOrigin::raw(&ast));
                        }
                        let primitive = crate::hir_def::prim_ty::PrimTy::from_name(
                            ctxt.f_ctxt.db(),
                            IdentId::new(ctxt.f_ctxt.db(), primitive),
                        )
                        .expect("validated frozen integer primitive");
                        let ty = TypeId::new(
                            ctxt.f_ctxt.db(),
                            crate::hir_def::TypeKind::Primitive(
                                primitive,
                                crate::hir_def::GenericArgListId::none(ctxt.f_ctxt.db()),
                            ),
                        );
                        Self::Cast(value, crate::hir_def::Partial::Present(ty))
                    }
                    Some(FrozenHoleValue::Ident(ident)) => {
                        Self::Path(Partial::Present(PathId::at_destination(
                            ctxt.f_ctxt.db(),
                            IdentId::new(ctxt.f_ctxt.db(), ident.spelling),
                        )))
                    }
                    Some(FrozenHoleValue::Code(code)) => {
                        return Self::lower_code(ctxt, &code, &ast);
                    }
                    _ => {
                        ctxt.f_ctxt.record_generation_error(
                            hole.syntax().text_range(),
                            "expression quotation hole requires Code<Expr> or a Boolean or integer splice",
                        );
                        return ctxt.push_invalid_expr(HirOrigin::raw(&ast));
                    }
                }
            }
            ast::ExprKind::Lit(lit) => {
                let Some(ast_lit) = lit.lit() else {
                    return ctxt.push_invalid_expr(HirOrigin::raw(&ast));
                };
                if let ast::LitKind::ByteString(byte_str) = ast_lit.kind() {
                    return Self::lower_byte_string(ctxt, &ast, byte_str);
                }
                let Some(lit) = LitKind::lower_ast(ctxt.f_ctxt, ast_lit) else {
                    return ctxt.push_invalid_expr(HirOrigin::raw(&ast));
                };
                Self::Lit(lit)
            }

            ast::ExprKind::Block(block) => {
                return Self::lower_block(ctxt, &ast, block, BlockKind::Normal, Vec::new());
            }

            ast::ExprKind::Closure(closure) => {
                let params = closure
                    .params()
                    .map(|params| FuncParamListId::lower_ast(ctxt.f_ctxt, params, false))
                    .unwrap_or_else(|| FuncParamListId::new(ctxt.f_ctxt.db(), Vec::new()));
                let ret_ty = closure
                    .ret_ty()
                    .map(|ret_ty| TypeId::lower_ast(ctxt.f_ctxt, ret_ty));
                let saved_local_len = ctxt.local_binders.len();
                // Within a spliced quote the uses of a binder carry its
                // hygienic name (`resolve_sub_quote_local_ident`), so a
                // parameter is bound under that name.
                let db = ctxt.f_ctxt.db();
                let mut binders = Vec::new();
                let mut hygienic = Vec::new();
                for param in params.data(db) {
                    let mut param = param.clone();
                    if let Some(written) = param.name() {
                        let local = ctxt.f_ctxt.resolve_sub_quote_local_ident(written.data(db));
                        param.name = Partial::Present(FuncParamName::Ident(local));
                        binders.push((local, written));
                    }
                    hygienic.push(param);
                }
                let params = FuncParamListId::new(db, hygienic);
                for (local, written) in binders {
                    ctxt.record_local_binder(local, Some(written));
                }
                let lets = ctxt.lower_param_lets(closure.params());
                let body = Self::lower_ast_after(ctxt, closure.body(), lets);
                ctxt.local_binders.truncate(saved_local_len);
                Self::Closure {
                    params,
                    ret_ty,
                    body,
                }
            }

            ast::ExprKind::Unsafe(unsafe_) => {
                return match unsafe_.block() {
                    Some(block) => {
                        Self::lower_block(ctxt, &ast, block, BlockKind::Unsafe, Vec::new())
                    }
                    None => ctxt.push_invalid_expr(HirOrigin::raw(&ast)),
                };
            }

            ast::ExprKind::Bin(bin) => {
                let lhs = Self::push_to_body_opt(ctxt, bin.lhs());
                let rhs = Self::push_to_body_opt(ctxt, bin.rhs());
                let op = bin.op().expect("parser guarantees op presence");
                let op = BinOp::lower_ast(op);
                Self::Bin(lhs, rhs, op)
            }

            ast::ExprKind::Un(un) => {
                let expr = Self::push_to_body_opt(ctxt, un.expr());
                let op = un.op().expect("parser guarantees op presence");
                let op = UnOp::lower_ast(op);
                Self::Un(expr, op)
            }

            ast::ExprKind::Cast(cast) => {
                let expr = Self::push_to_body_opt(ctxt, cast.expr());
                let ty = TypeId::lower_ast_partial(ctxt.f_ctxt, cast.ty());
                Self::Cast(expr, ty)
            }

            ast::ExprKind::Try(try_) => Self::Try(Self::push_to_body_opt(ctxt, try_.expr())),

            ast::ExprKind::Call(call) => {
                let args = CallArg::lower_args(ctxt, call.args());
                let callee = Self::push_to_body_opt(ctxt, call.callee());
                Self::Call(callee, args)
            }

            ast::ExprKind::MacroCall(call) => {
                let name = builtin_macro_name(&call);
                if let Some(format) = name.as_deref().and_then(FormatMacro::from_name) {
                    return Self::lower_format_macro(ctxt, &ast, &call, format);
                }
                if name.as_deref() != Some("assert") {
                    return ctxt.push_expr(Self::UnsupportedMacroCall, HirOrigin::raw(&ast));
                }
                let args = call
                    .args()
                    .map(|args| {
                        args.into_iter()
                            .map(|arg| CallArg::lower_ast(ctxt, arg))
                            .collect()
                    })
                    .unwrap_or_default();
                Self::Assert(args)
            }

            ast::ExprKind::MethodCall(method_call) => {
                let receiver = Self::push_to_body_opt(ctxt, method_call.receiver());
                let method_name =
                    IdentId::lower_token_partial(ctxt.f_ctxt, method_call.method_name());
                let generic_args =
                    GenericArgListId::lower_ast_opt(ctxt.f_ctxt, method_call.generic_args());
                let args = CallArg::lower_args(ctxt, method_call.args());
                Self::MethodCall(receiver, method_name, generic_args, args)
            }

            ast::ExprKind::Path(path) => {
                if let Some(authored) = path.path()
                    && let Some(segment) = authored.segments().next()
                    && let Some(ast::PathSegmentKind::Ident(ident)) = segment.kind()
                {
                    // An item that a block splices declares the name itself.
                    if !super::path::open_name_bound_by_splice(
                        ctxt.f_ctxt,
                        path.syntax(),
                        ident.text(),
                    ) {
                        ctxt.validate_open_name_use(ident.text(), ident.text_range());
                    }
                }
                let path = PathId::lower_ast_partial(ctxt.f_ctxt, path.path());
                Self::Path(path)
            }

            ast::ExprKind::RecordInit(record_init) => {
                let path = PathId::lower_ast_partial(ctxt.f_ctxt, record_init.path());
                let fields = record_init
                    .fields()
                    .map(|fields| {
                        fields
                            .into_iter()
                            .map(|field| Field::lower_ast(ctxt, field))
                            .collect()
                    })
                    .unwrap_or_default();
                Self::RecordInit(path, fields)
            }

            ast::ExprKind::Field(field) => {
                let receiver = Self::push_to_body_opt(ctxt, field.receiver());
                if let Some(hole) = field.field_hole() {
                    let range = hole.syntax().text_range();
                    let index = ctxt.f_ctxt.lower_field_hole_index(range);
                    let expr = ctxt.push_expr(Self::Field(receiver, index), HirOrigin::raw(&ast));
                    if let Some(splice) = ctxt.f_ctxt.field_splice(range) {
                        ctxt.reflected_fields.projections.insert(expr, splice);
                    }
                    return expr;
                }
                let field = if let Some(name) = field.field_name() {
                    Some(FieldIndex::Ident(IdentId::lower_token(ctxt.f_ctxt, name))).into()
                } else if let Some(num) = field.field_index() {
                    Some(FieldIndex::Index(IntegerId::lower_ast(ctxt.f_ctxt, num))).into()
                } else {
                    None.into()
                };
                Self::Field(receiver, field)
            }

            ast::ExprKind::Index(index) => {
                let indexed = Self::push_to_body_opt(ctxt, index.expr());
                let index = Self::push_to_body_opt(ctxt, index.index());
                Self::Bin(indexed, index, BinOp::Index)
            }

            ast::ExprKind::Tuple(tup) => {
                let mut elems = Vec::new();
                for elem in tup.elems() {
                    match elem {
                        Some(elem) => Self::lower_list_elem_into(ctxt, elem, &mut elems),
                        None => elems.push(Self::push_to_body_opt(ctxt, None)),
                    }
                }
                Self::Tuple(elems)
            }

            ast::ExprKind::Array(array) => {
                let elems = array
                    .elems()
                    .map(|elem| Self::push_to_body_opt(ctxt, elem))
                    .collect();
                Self::Array(elems)
            }

            ast::ExprKind::ArrayRep(array_rep) => {
                let val = Self::push_to_body_opt(ctxt, array_rep.val());
                let len = array_rep
                    .len()
                    .map(|ast| Body::lower_ast_nameless(ctxt.f_ctxt, ast))
                    .into();
                Self::ArrayRep(val, len)
            }

            ast::ExprKind::If(if_) => {
                let saved_local_len = ctxt.local_binders.len();
                let cond = Cond::push_to_body_opt(ctxt, if_.cond());
                let then = Expr::push_to_body_opt(
                    ctxt,
                    if_.then()
                        .and_then(|body| ast::Expr::cast(body.syntax().clone())),
                );
                ctxt.local_binders.truncate(saved_local_len);
                let else_ = if_.else_().map(|ast| Self::lower_ast(ctxt, ast));
                Self::If(cond, then, else_)
            }

            ast::ExprKind::Match(match_) => {
                let scrutinee = Self::push_to_body_opt(ctxt, match_.scrutinee());
                let arm = match_
                    .arms()
                    .map(|arms| {
                        let mut out = Vec::new();
                        MatchArm::lower_arm_list(ctxt, arms, &mut out);
                        out
                    })
                    .into();

                Self::Match(scrutinee, arm)
            }

            ast::ExprKind::With(with_) => {
                // Lower `with (K = v, ..) { body }` and `with (v, ..) { body }`
                // into HIR::Expr::With(bindings, body)
                let mut bindings = Vec::new();
                if let Some(params) = with_.params() {
                    for p in params {
                        let value = Self::push_to_body_opt(ctxt, p.value_expr());
                        let key_path = if p.eq().is_some() {
                            // Lower key path directly so multi-segment paths are preserved.
                            Some(PathId::lower_ast_partial(ctxt.f_ctxt, p.path()))
                        } else {
                            None
                        };
                        bindings.push(super::super::hir_def::expr::WithBinding { key_path, value });
                    }
                }

                let body_expr = with_
                    .body()
                    .and_then(|b| ast::Expr::cast(b.syntax().clone()));
                let body = Self::push_to_body_opt(ctxt, body_expr);
                Self::With(bindings, body)
            }

            ast::ExprKind::Paren(paren) => {
                return Self::push_to_body_opt(ctxt, paren.expr());
            }

            ast::ExprKind::Assign(assign) => {
                let lhs = Self::push_to_body_opt(ctxt, assign.lhs_expr());
                let rhs = Self::push_to_body_opt(ctxt, assign.rhs_expr());
                Self::Assign(lhs, rhs)
            }

            ast::ExprKind::AugAssign(aug_assign) => {
                let lhs = Self::push_to_body_opt(ctxt, aug_assign.lhs_expr());
                let rhs = Self::push_to_body_opt(ctxt, aug_assign.rhs_expr());
                let op = aug_assign.op().expect("parser guarantees op presence");
                let op = ArithBinOp::lower_ast(op);
                Self::AugAssign(lhs, rhs, op)
            }

            // `let` expressions are condition-only and lowered through `Cond`.
            ast::ExprKind::Let(_) => return ctxt.push_invalid_expr(HirOrigin::raw(&ast)),
        };

        ctxt.push_expr(expr, HirOrigin::raw(&ast))
    }

    /// Lowers a byte string literal `b"..."` directly to a fixed-length `[u8; N]`
    /// array expression: `[b_0, b_1, ...]` for `N > 0`, and `[b'\x00'; 0]` for
    /// `N = 0` so the element type stays `u8` even without contextual typing.
    fn lower_byte_string(
        ctxt: &mut BodyCtxt<'_, 'db>,
        ast: &ast::Expr,
        byte_str: ast::LitByteString,
    ) -> ExprId {
        let Ok(bytes) = byte_str.value() else {
            return ctxt.push_invalid_expr(HirOrigin::raw(ast));
        };
        let ptr = SyntaxNodePtr::new(ast.syntax());
        if bytes.is_empty() {
            let zero = ctxt.push_expr(Self::Lit(LitKind::Byte(0)), HirOrigin::Expanded(ptr));
            let len = Body::lower_synthetic_usize(ctxt.f_ctxt, 0, ptr);
            return ctxt.push_expr(
                Self::ArrayRep(zero, Partial::Present(len)),
                HirOrigin::Expanded(ptr),
            );
        }
        let elems = bytes
            .into_iter()
            .map(|byte| ctxt.push_expr(Self::Lit(LitKind::Byte(byte)), HirOrigin::Expanded(ptr)))
            .collect();
        ctxt.push_expr(Self::Array(elems), HirOrigin::Expanded(ptr))
    }

    /// Lowers `block` as the expression `ast`, which is the block itself or
    /// the `unsafe` block wrapping it, its statements following `leading`.
    fn lower_block(
        ctxt: &mut BodyCtxt<'_, 'db>,
        ast: &ast::Expr,
        block: ast::BlockExpr,
        kind: BlockKind,
        leading: Vec<StmtId>,
    ) -> ExprId {
        ctxt.f_ctxt.enter_block_scope();
        let saved_local_len = ctxt.local_binders.len();
        let mut stmts = leading;
        let mut spread_tail = false;
        for element in block
            .syntax()
            .children()
            .filter_map(ast::DeclListElement::cast)
        {
            let stmt: ast::Stmt = match element {
                ast::DeclListElement::Element(stmt) => stmt,
                ast::DeclListElement::Spread(hole) => {
                    Self::lower_stmt_spread(ctxt, hole, &mut stmts);
                    spread_tail = true;
                    continue;
                }
            };
            if let ast::StmtKind::Expr(expr_stmt) = stmt.kind()
                && let Some(expr) = expr_stmt.expr()
                && let ast::ExprKind::QuoteHole(hole) = expr.kind()
                && let Some(common::generation::FrozenHoleValue::Code(code)) =
                    ctxt.f_ctxt.current_hole(hole.syntax().text_range())
                && code.kind() == common::generation::FrozenCodeKind::Item
            {
                Self::lower_block_item_code(ctxt.f_ctxt, &code, hole.syntax().text_range());
                continue;
            }
            stmts.push(Stmt::push_to_body(ctxt, stmt));
            spread_tail = false;
        }
        // A final spread supplies statements, even if its last statement is
        // an expression or the spread is empty. Neither gives the block a value.
        if spread_tail
            && stmts
                .last()
                .is_some_and(|&id| matches!(ctxt.stmts[id], Partial::Present(Stmt::Expr(_))))
        {
            let unit = ctxt.push_expr(Self::Tuple(Vec::new()), HirOrigin::Synthetic);
            stmts.push(ctxt.push_stmt(Stmt::Expr(unit), HirOrigin::Synthetic));
        }
        ctxt.local_binders.truncate(saved_local_len);
        let expr_id = ctxt.push_expr(Self::Block(stmts, kind), HirOrigin::raw(ast));

        for item in block.items() {
            ItemKind::lower_ast(ctxt.f_ctxt, item);
        }

        ctxt.f_ctxt.leave_block_scope(expr_id);
        expr_id
    }

    fn lower_stmt_spread(
        ctxt: &mut BodyCtxt<'_, 'db>,
        hole: ast::QuoteHole,
        stmts: &mut Vec<StmtId>,
    ) {
        let frame_count = ctxt.f_ctxt.quote_frames.len();
        super::generated::lower_declaration_spread(
            ctxt,
            hole,
            common::generation::FrozenCodeKind::Stmts,
            &mut |ctxt, stmt: ast::Stmt| {
                // Keep each statement's existing writer-frame isolation while
                // scoped bindings stay live across the statements they enclose.
                let frames = ctxt.f_ctxt.quote_frames[frame_count..].to_vec();
                stmts.push(Stmt::push_to_body(ctxt, stmt));
                while ctxt.f_ctxt.quote_frames.len() > frame_count {
                    ctxt.f_ctxt.pop_quote_frame();
                }
                ctxt.f_ctxt.quote_frames.extend(frames);
            },
        );
    }

    fn lower_block_item_code(
        ctxt: &mut super::FileLowerCtxt<'db>,
        code: &common::generation::FrozenCode,
        range: parser::TextRange,
    ) {
        use common::generation::{FrozenCode, FrozenCodeKind, FrozenHoleValue, ScopedBindingKind};
        let (quote_file, quote_range, producer_module, producer_block, holes) = match code {
            FrozenCode::BindScoped {
                binder: ScopedBindingKind::Receiver,
                body,
            } if body.kind() == FrozenCodeKind::Item => {
                ctxt.lower_receiver_items(Some(range), |ctxt| {
                    Self::lower_block_item_code(ctxt, body, range);
                });
                return;
            }
            FrozenCode::Empty {
                kind: FrozenCodeKind::Item,
            } => return,
            FrozenCode::Concat {
                kind: FrozenCodeKind::Item,
                parts,
            } => {
                for part in parts {
                    Self::lower_block_item_code(ctxt, part, range);
                }
                return;
            }
            FrozenCode::Template {
                kind: FrozenCodeKind::Item,
                quote_file,
                quote_range,
                producer_module,
                producer_block,
                holes,
                ..
            } => (
                quote_file,
                quote_range,
                producer_module,
                producer_block,
                holes,
            ),
            _ => {
                ctxt.record_generation_error(range, "block item splice requires Code<Item>");
                return;
            }
        };
        let (quote, frame) = ctxt.resolve_quote_template(
            quote_file,
            *quote_range,
            *producer_module,
            *producer_block,
            true,
            holes.clone(),
        );
        ctxt.quote_frames.push(frame);
        if let Some(item_list) = quote.item_list() {
            for child in item_list.syntax().children() {
                if let Some(item) = ast::Item::cast(child.clone()) {
                    ItemKind::lower_ast(ctxt, item);
                } else if let Some(hole) = ast::QuoteHole::cast(child)
                    && let Some(FrozenHoleValue::Code(nested)) =
                        ctxt.current_hole(hole.syntax().text_range())
                {
                    Self::lower_block_item_code(ctxt, &nested, hole.syntax().text_range());
                }
            }
        } else if let Some(block) = quote.body() {
            for item in block.items() {
                ItemKind::lower_ast(ctxt, item);
            }
            for stmt in block.stmts() {
                if let ast::StmtKind::Expr(expr_stmt) = stmt.kind()
                    && let Some(expr) = expr_stmt.expr()
                    && let ast::ExprKind::QuoteHole(hole) = expr.kind()
                    && let Some(FrozenHoleValue::Code(nested)) =
                        ctxt.current_hole(hole.syntax().text_range())
                {
                    Self::lower_block_item_code(ctxt, &nested, hole.syntax().text_range());
                }
            }
        }
        ctxt.quote_frames.pop();
    }

    pub(super) fn push_to_body_opt(ctxt: &mut BodyCtxt<'_, '_>, ast: Option<ast::Expr>) -> ExprId {
        if let Some(ast) = ast {
            Expr::lower_ast(ctxt, ast)
        } else {
            ctxt.push_missing_expr()
        }
    }

    /// `ast` begun by `lets`, the destructuring of its parameters: a block
    /// takes them before its own statements, and any other expression is
    /// the tail of a block of them.
    pub(super) fn lower_ast_after(
        ctxt: &mut BodyCtxt<'_, 'db>,
        ast: Option<ast::Expr>,
        lets: Vec<StmtId>,
    ) -> ExprId {
        if lets.is_empty() {
            return Self::push_to_body_opt(ctxt, ast);
        }
        let Some(ast) = ast else {
            return ctxt.push_missing_expr();
        };
        if let ast::ExprKind::Block(block) = ast.kind() {
            return Self::lower_block(ctxt, &ast, block, BlockKind::Normal, lets);
        }
        ctxt.f_ctxt.enter_block_scope();
        let ptr = SyntaxNodePtr::new(ast.syntax());
        let tail = Self::lower_ast(ctxt, ast);
        let tail = ctxt.push_stmt(Stmt::Expr(tail), HirOrigin::Expanded(ptr));
        let stmts = lets.into_iter().chain([tail]).collect();
        let block = ctxt.push_expr(
            Self::Block(stmts, BlockKind::Normal),
            HirOrigin::Expanded(ptr),
        );
        ctxt.f_ctxt.leave_block_scope(block);
        block
    }

    /// Lowers the types written by `quote type { .. }` where the quotation is
    /// written, one entry per element; a list splice has none.
    fn lower_quote_types(
        ctxt: &mut BodyCtxt<'_, 'db>,
        quote: &ast::QuoteExpr,
    ) -> Vec<Option<TypeId<'db>>> {
        let Some(list) = quote.type_list() else {
            return Vec::new();
        };
        let holes = crate::core::meta::quote_holes(quote)
            .unwrap_or_default()
            .iter()
            .map(|hole| hole.syntax().text_range())
            .collect();
        let saved = ctxt.f_ctxt.writer_holes.replace(holes);
        let types = list
            .into_iter()
            .map(|ty| match ty.kind() {
                ast::TypeKind::QuoteHole(hole) if hole.is_spread() => None,
                _ => Some(TypeId::lower_ast(ctxt.f_ctxt, ty)),
            })
            .collect();
        ctxt.f_ctxt.writer_holes = saved;
        types
    }

    /// Lowers one element of an expression list: an expression, or a list
    /// splice `${..xs}`, which stands for each initializer of a `Code<Init>`.
    fn lower_list_elem_into(ctxt: &mut BodyCtxt<'_, 'db>, elem: ast::Expr, out: &mut Vec<ExprId>) {
        use common::generation::{FrozenCode, FrozenHoleValue};
        let ast::ExprKind::QuoteHole(hole) = elem.kind() else {
            out.push(Self::lower_ast(ctxt, elem));
            return;
        };
        if !hole.is_spread() {
            out.push(Self::lower_ast(ctxt, elem));
            return;
        }
        match ctxt.f_ctxt.current_hole(hole.syntax().text_range()) {
            Some(FrozenHoleValue::Code(FrozenCode::Empty { .. })) => {}
            Some(FrozenHoleValue::Code(FrozenCode::InitList(items))) => {
                for item in &items {
                    out.push(Self::lower_code(ctxt, item, &elem));
                }
            }
            _ => {
                ctxt.f_ctxt.record_generation_error(
                    hole.syntax().text_range(),
                    "expression list splice requires a `Code<Init>` splice",
                );
                out.push(ctxt.push_invalid_expr(HirOrigin::raw(&elem)));
            }
        }
    }

    fn lower_code(
        ctxt: &mut BodyCtxt<'_, 'db>,
        code: &common::generation::FrozenCode,
        origin_ast: &ast::Expr,
    ) -> ExprId {
        use common::generation::{FrozenCode, FrozenCodeKind, FrozenDeclKind, FrozenTy};
        let db = ctxt.f_ctxt.db();
        match code {
            FrozenCode::StringLiteral(value) => ctxt.push_expr(
                Self::Lit(LitKind::String(StringId::from_str(db, value))),
                HirOrigin::raw(origin_ast),
            ),
            FrozenCode::ScopedBinding {
                binder: common::generation::ScopedBindingKind::Local,
                depth,
                label,
                declaration: false,
            } => {
                let origin = HirOrigin::raw(origin_ast);
                let range = origin_ast.syntax().text_range();
                let Some(name) =
                    ctxt.f_ctxt
                        .lower_local_binding(*depth, &label.spelling, ctxt.id, false, range)
                else {
                    return ctxt.push_invalid_expr(origin);
                };
                if !ctxt.local_binders.iter().any(|binder| binder.ident == name) {
                    ctxt.f_ctxt.record_generation_error(
                        range,
                        "local binding is not in scope in this initializer or sibling block",
                    );
                    return ctxt.push_invalid_expr(origin);
                }
                ctxt.push_expr(
                    Self::Path(Partial::Present(PathId::from_ident(db, name))),
                    origin,
                )
            }
            FrozenCode::ScopedBinding {
                binder: common::generation::ScopedBindingKind::Receiver,
                depth,
                label,
                declaration: false,
            } => {
                let origin = HirOrigin::raw(origin_ast);
                match ctxt.f_ctxt.lower_receiver_binding(
                    *depth,
                    &label.spelling,
                    false,
                    ctxt.receiver_site.map(|pattern| (ctxt.id, pattern)),
                    origin_ast.syntax().text_range(),
                ) {
                    Some(name) => ctxt.push_expr(
                        Self::Path(Partial::Present(PathId::from_ident(db, name))),
                        origin,
                    ),
                    None => ctxt.push_invalid_expr(origin),
                }
            }
            FrozenCode::FieldBinding { field, slot } => {
                let ident = super::field_binding_ident(db, *slot, field.index);
                let expr = ctxt.push_expr(
                    Self::Path(Partial::Present(PathId::from_ident(db, ident))),
                    HirOrigin::raw(origin_ast),
                );
                let splice = ctxt
                    .f_ctxt
                    .thaw_field_splice(field, origin_ast.syntax().text_range());
                let pattern = ctxt.reflected_slot(*slot);
                ctxt.reflected_fields
                    .references
                    .insert(expr, (splice, pattern));
                expr
            }
            FrozenCode::ConstructType { ty, inits } => match ty {
                FrozenTy::Tuple(elems) => {
                    if inits.len() != elems.len() {
                        ctxt.f_ctxt.record_generation_error(
                            origin_ast.syntax().text_range(),
                            "tuple constructor argument count does not match tuple arity",
                        );
                        return ctxt.push_invalid_expr(HirOrigin::raw(origin_ast));
                    }
                    let exprs = inits
                        .iter()
                        .map(|init| Self::lower_code(ctxt, init, origin_ast))
                        .collect();
                    ctxt.push_expr(Self::Tuple(exprs), HirOrigin::raw(origin_ast))
                }
                FrozenTy::Declared {
                    kind: FrozenDeclKind::Struct,
                    decl,
                    args,
                } => {
                    let Some(record) = ctxt.f_ctxt.frozen_record(decl, FrozenDeclKind::Struct)
                    else {
                        return ctxt.push_invalid_expr(HirOrigin::raw(origin_ast));
                    };
                    let generic_args = args.as_deref().map_or_else(
                        || GenericArgListId::none(db),
                        |args| GenericArgListId::thaw(ctxt.f_ctxt, args),
                    );
                    let path = record.path(db, generic_args);
                    if record.is_tuple_struct(db) {
                        if record.field_count(db, None) != Some(inits.len()) {
                            ctxt.f_ctxt.record_generation_error(
                                origin_ast.syntax().text_range(),
                                "struct constructor argument count does not match field count",
                            );
                            return ctxt.push_invalid_expr(HirOrigin::raw(origin_ast));
                        }
                        let callee = ctxt.push_expr(
                            Self::Path(Partial::Present(path)),
                            HirOrigin::raw(origin_ast),
                        );
                        let call_args = inits
                            .iter()
                            .map(|init| CallArg {
                                label: None,
                                expr: Self::lower_code(ctxt, init, origin_ast),
                            })
                            .collect();
                        ctxt.push_expr(Self::Call(callee, call_args), HirOrigin::raw(origin_ast))
                    } else {
                        let labels = record.field_labels(db, None).unwrap_or_default();
                        if labels.len() != inits.len() {
                            ctxt.f_ctxt.record_generation_error(
                                origin_ast.syntax().text_range(),
                                "struct constructor initializer count does not match field count",
                            );
                            return ctxt.push_invalid_expr(HirOrigin::raw(origin_ast));
                        }
                        let fields = labels
                            .into_iter()
                            .zip(inits)
                            .map(|(label, init)| Field {
                                label: label.to_opt(),
                                expr: Self::lower_code(ctxt, init, origin_ast),
                            })
                            .collect();
                        ctxt.push_expr(
                            Self::RecordInit(Partial::Present(path), fields),
                            HirOrigin::raw(origin_ast),
                        )
                    }
                }
                _ => {
                    ctxt.f_ctxt.record_generation_error(
                        origin_ast.syntax().text_range(),
                        "construct requires a struct or tuple type",
                    );
                    ctxt.push_invalid_expr(HirOrigin::raw(origin_ast))
                }
            },
            FrozenCode::ConstructVariant { variant, inits } => {
                let Some(record) = ctxt
                    .f_ctxt
                    .frozen_record(&variant.decl, FrozenDeclKind::Enum)
                else {
                    return ctxt.push_invalid_expr(HirOrigin::raw(origin_ast));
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
                    Some(super::RecordVariantShape::Unit) => {
                        if !inits.is_empty() {
                            ctxt.f_ctxt.record_generation_error(
                                origin_ast.syntax().text_range(),
                                "unit enum variant constructor takes no initializers",
                            );
                            return ctxt.push_invalid_expr(HirOrigin::raw(origin_ast));
                        }
                        ctxt.push_expr(
                            Self::Path(Partial::Present(variant_path)),
                            HirOrigin::raw(origin_ast),
                        )
                    }
                    Some(super::RecordVariantShape::Tuple(count)) => {
                        if count != inits.len() {
                            ctxt.f_ctxt.record_generation_error(
                                origin_ast.syntax().text_range(),
                                "enum variant constructor argument count does not match field count",
                            );
                            return ctxt.push_invalid_expr(HirOrigin::raw(origin_ast));
                        }
                        let callee = ctxt.push_expr(
                            Self::Path(Partial::Present(variant_path)),
                            HirOrigin::raw(origin_ast),
                        );
                        let call_args = inits
                            .iter()
                            .map(|init| CallArg {
                                label: None,
                                expr: Self::lower_code(ctxt, init, origin_ast),
                            })
                            .collect();
                        ctxt.push_expr(Self::Call(callee, call_args), HirOrigin::raw(origin_ast))
                    }
                    Some(super::RecordVariantShape::Record) => {
                        let labels = record
                            .field_labels(db, Some(variant.variant_index))
                            .unwrap_or_default();
                        if labels.len() != inits.len() {
                            ctxt.f_ctxt.record_generation_error(
                                origin_ast.syntax().text_range(),
                                "enum variant constructor initializer count does not match field count",
                            );
                            return ctxt.push_invalid_expr(HirOrigin::raw(origin_ast));
                        }
                        let fields = labels
                            .into_iter()
                            .zip(inits)
                            .map(|(label, init)| Field {
                                label: label.to_opt(),
                                expr: Self::lower_code(ctxt, init, origin_ast),
                            })
                            .collect();
                        ctxt.push_expr(
                            Self::RecordInit(Partial::Present(variant_path), fields),
                            HirOrigin::raw(origin_ast),
                        )
                    }
                    None => {
                        ctxt.f_ctxt.record_generation_error(
                            origin_ast.syntax().text_range(),
                            "invalid enum variant constructor splice",
                        );
                        ctxt.push_invalid_expr(HirOrigin::raw(origin_ast))
                    }
                }
            }
            FrozenCode::Template {
                kind: FrozenCodeKind::Expr,
                quote_file,
                quote_range,
                producer_module,
                producer_block,
                holes,
                ..
            } => {
                let (quote, mut frame) = ctxt.f_ctxt.resolve_quote_template(
                    quote_file,
                    *quote_range,
                    *producer_module,
                    *producer_block,
                    true,
                    holes.clone(),
                );
                ctxt.validate_frame_open_names(&mut frame);
                ctxt.f_ctxt.quote_frames.push(frame);
                let expr_id = if let Some(block) = quote.body() {
                    let stmts = block.stmts().collect::<Vec<_>>();
                    if stmts.len() == 1
                        && block.items().next().is_none()
                        && let ast::StmtKind::Expr(expr_stmt) = stmts[0].kind()
                        && let Some(expr) = expr_stmt.expr()
                    {
                        Self::lower_ast(ctxt, expr)
                    } else {
                        Self::lower_block(ctxt, origin_ast, block, BlockKind::Normal, Vec::new())
                    }
                } else {
                    ctxt.f_ctxt.record_generation_error(
                        *quote_range,
                        "expression quotation requires a block expression body",
                    );
                    ctxt.push_invalid_expr(HirOrigin::raw(origin_ast))
                };
                ctxt.f_ctxt.quote_frames.pop();
                expr_id
            }
            _ => {
                ctxt.f_ctxt.record_generation_error(
                    origin_ast.syntax().text_range(),
                    "expression quotation hole requires Code<Expr> splice",
                );
                ctxt.push_invalid_expr(HirOrigin::raw(origin_ast))
            }
        }
    }
}

/// The name of a builtin macro call, `name!(..)`.
fn builtin_macro_name(call: &ast::MacroCallExpr) -> Option<String> {
    let Some(ast::ExprKind::Path(callee)) = call.callee().map(|callee| callee.kind()) else {
        return None;
    };
    let mut segments = callee.path()?.segments();
    let segment = segments.next()?;
    if segments.next().is_some() || segment.generic_args().is_some() {
        return None;
    }
    let Some(ast::PathSegmentKind::Ident(ident)) = segment.kind() else {
        return None;
    };
    Some(ident.text().to_string())
}

/// The builtin macros that format their arguments: `format!`, `write!` and
/// the `print!` family.
#[derive(Clone, Copy)]
enum FormatMacro {
    Format,
    Write,
    Writeln,
    Print,
    Println,
    Eprint,
    Eprintln,
}

impl FormatMacro {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "format" => Self::Format,
            "write" => Self::Write,
            "writeln" => Self::Writeln,
            "print" => Self::Print,
            "println" => Self::Println,
            "eprint" => Self::Eprint,
            "eprintln" => Self::Eprintln,
            _ => return None,
        })
    }
}

impl<'db> Expr<'db> {
    /// Expands `format!(a, b)` to
    /// `{ var %text = core::MemBuffer::empty(); std::io::Display::fmt(a, mut %text); ..; %text }`.
    /// Each argument is formatted by a statement of its own, so it may be a
    /// view. `print!` passes the text to `std::io::print_buffer` instead,
    /// `eprint!` to `std::io::eprint_buffer`, and their `ln` forms add a
    /// newline first.
    ///
    /// `write!(mut buf, a, b)` formats into `buf` itself, bound once before
    /// the arguments as `let %text: core::MemBuffer = mut buf`, as is a block
    /// that ends in such a grant, and `writeln!` adds a newline. A buffer
    /// written otherwise, or none, takes the text `format!` builds
    /// through `core::MemBuffer::extend_from(buf, %text.span())`, a call that
    /// checks it as the `mut` argument it must be, so `write!(buf, a)` asks
    /// for `mut buf`.
    fn lower_format_macro(
        ctxt: &mut BodyCtxt<'_, 'db>,
        ast: &ast::Expr,
        call: &ast::MacroCallExpr,
        format: FormatMacro,
    ) -> ExprId {
        let db = ctxt.f_ctxt.db();
        let ptr = SyntaxNodePtr::new(ast.syntax());
        let text = PathId::from_ident(db, IdentId::new(db, "%text".to_owned()));
        // `core` and `std` are `ingot` within themselves, so std can use the
        // macros.
        let buffer_ty = ctxt
            .f_ctxt
            .builtin_ingot_path(IngotKind::Core, "core")
            .push_str(db, "MemBuffer");
        let io = ctxt
            .f_ctxt
            .builtin_ingot_path(IngotKind::Std, "std")
            .push_str(db, "io");
        let text_path = |ctxt: &mut BodyCtxt<'_, 'db>| {
            ctxt.push_expr(Self::Path(Partial::Present(text)), HirOrigin::Expanded(ptr))
        };
        let call_path = |ctxt: &mut BodyCtxt<'_, 'db>, callee, args: Vec<ExprId>, ptr| {
            let callee = ctxt.push_expr(
                Self::Path(Partial::Present(callee)),
                HirOrigin::Expanded(ptr),
            );
            let args = args
                .into_iter()
                .map(|expr| CallArg { label: None, expr })
                .collect();
            ctxt.push_expr(Self::Call(callee, args), HirOrigin::Expanded(ptr))
        };
        let mut args = call.args().into_iter().flatten();

        ctxt.f_ctxt.enter_block_scope();
        // `write!`'s buffer, if given, and the span its errors point at.
        let buffer = matches!(format, FormatMacro::Write | FormatMacro::Writeln).then(|| {
            args.next().map_or((None, ptr), |arg| {
                let buffer = Self::push_to_body_opt(ctxt, arg.expr());
                (Some(buffer), SyntaxNodePtr::new(arg.syntax()))
            })
        });
        let access = buffer.and_then(|(buffer, _)| buffer).filter(|&buffer| {
            let mut expr = buffer;
            loop {
                match &ctxt.exprs[expr] {
                    Partial::Present(Self::Un(_, UnOp::Mut)) => return true,
                    Partial::Present(Self::Block(stmts, _)) => {
                        match stmts.last().map(|&stmt| &ctxt.stmts[stmt]) {
                            Some(Partial::Present(Stmt::Expr(tail))) => expr = *tail,
                            _ => return false,
                        }
                    }
                    _ => return false,
                }
            }
        });
        let (marker, ty, init) = match access {
            Some(buffer) => {
                let ty = TypeId::new(db, TypeKind::Path(Partial::Present(buffer_ty)));
                (BindingMarker::Plain, Some(ty), buffer)
            }
            None => {
                let empty = call_path(ctxt, buffer_ty.push_str(db, "empty"), Vec::new(), ptr);
                (BindingMarker::Var, None, empty)
            }
        };
        let pat = ctxt.push_pat(
            Pat::Path(Partial::Present(text), marker),
            HirOrigin::Expanded(ptr),
        );
        let mut stmts = vec![ctxt.push_stmt(
            Stmt::Let(pat, ty, Some(init), None),
            HirOrigin::Expanded(ptr),
        )];
        // Each argument's call has the argument's span, which its errors
        // point at.
        let mut values = args
            .map(|arg| {
                let ptr = SyntaxNodePtr::new(arg.syntax());
                (Self::push_to_body_opt(ctxt, arg.expr()), ptr)
            })
            .collect::<Vec<_>>();
        if matches!(
            format,
            FormatMacro::Writeln | FormatMacro::Println | FormatMacro::Eprintln
        ) {
            let newline = ctxt.push_expr(
                Self::Lit(LitKind::String(StringId::from_str(db, "\n"))),
                HirOrigin::Expanded(ptr),
            );
            values.push((newline, ptr));
        }
        for (value, ptr) in values {
            let target = text_path(ctxt);
            let target = ctxt.push_expr(Self::Un(target, UnOp::Mut), HirOrigin::Expanded(ptr));
            let fmt = io.push_str(db, "Display").push_str(db, "fmt");
            let call = call_path(ctxt, fmt, vec![value, target], ptr);
            stmts.push(ctxt.push_stmt(Stmt::Expr(call), HirOrigin::Expanded(ptr)));
        }
        let tail = match format {
            FormatMacro::Format => Some(text_path(ctxt)),
            FormatMacro::Write | FormatMacro::Writeln => {
                buffer.filter(|_| access.is_none()).map(|(buffer, ptr)| {
                    let text = text_path(ctxt);
                    let span = ctxt.push_expr(
                        Self::MethodCall(
                            text,
                            Partial::Present(IdentId::new(db, "span".to_owned())),
                            GenericArgListId::none(db),
                            Vec::new(),
                        ),
                        HirOrigin::Expanded(ptr),
                    );
                    let args = buffer.into_iter().chain([span]).collect();
                    call_path(ctxt, buffer_ty.push_str(db, "extend_from"), args, ptr)
                })
            }
            FormatMacro::Print
            | FormatMacro::Println
            | FormatMacro::Eprint
            | FormatMacro::Eprintln => {
                let sink = if matches!(format, FormatMacro::Print | FormatMacro::Println) {
                    "print_buffer"
                } else {
                    "eprint_buffer"
                };
                let text = text_path(ctxt);
                Some(call_path(ctxt, io.push_str(db, sink), vec![text], ptr))
            }
        };
        stmts.extend(tail.map(|tail| ctxt.push_stmt(Stmt::Expr(tail), HirOrigin::Expanded(ptr))));
        let block = ctxt.push_expr(
            Self::Block(stmts, BlockKind::Normal),
            HirOrigin::Expanded(ptr),
        );
        ctxt.f_ctxt.leave_block_scope(block);
        block
    }
}

impl Cond {
    pub(super) fn push_to_body_opt<'db>(
        ctxt: &mut BodyCtxt<'_, 'db>,
        ast: Option<ast::Expr>,
    ) -> CondId {
        if let Some(ast) = ast {
            Self::lower_ast(ctxt, ast)
        } else {
            ctxt.push_missing_cond()
        }
    }

    fn lower_ast<'db>(ctxt: &mut BodyCtxt<'_, 'db>, ast: ast::Expr) -> CondId {
        let cond = match ast.kind() {
            ast::ExprKind::Let(let_expr) => {
                let saved_local_len = ctxt.local_binders.len();
                let pat = Pat::lower_ast_opt(ctxt, let_expr.pat());
                let new_locals: Vec<_> = ctxt.local_binders.drain(saved_local_len..).collect();
                let scrutinee = Expr::push_to_body_opt(ctxt, let_expr.expr());
                ctxt.local_binders.extend(new_locals);
                Self::Let(pat, scrutinee)
            }

            ast::ExprKind::Bin(bin)
                if matches!(
                    bin.op(),
                    Some(ast::BinOp::Logical(ast::LogicalBinOp::And(_)))
                        | Some(ast::BinOp::Logical(ast::LogicalBinOp::Or(_)))
                ) =>
            {
                let op = LogicalBinOp::lower_ast(match bin.op().expect("parser guarantees op") {
                    ast::BinOp::Logical(op) => op,
                    _ => unreachable!(),
                });
                if matches!(op, LogicalBinOp::Or) {
                    let saved_local_len = ctxt.local_binders.len();
                    let lhs = Cond::push_to_body_opt(ctxt, bin.lhs());
                    ctxt.local_binders.truncate(saved_local_len);
                    let rhs = Cond::push_to_body_opt(ctxt, bin.rhs());
                    ctxt.local_binders.truncate(saved_local_len);
                    Self::Bin(lhs, rhs, op)
                } else {
                    let lhs = Cond::push_to_body_opt(ctxt, bin.lhs());
                    let rhs = Cond::push_to_body_opt(ctxt, bin.rhs());
                    Self::Bin(lhs, rhs, op)
                }
            }

            ast::ExprKind::Paren(paren) => {
                return Cond::push_to_body_opt(ctxt, paren.expr());
            }

            _ => {
                let expr = Expr::lower_ast(ctxt, ast);
                Self::Expr(expr)
            }
        };

        ctxt.push_cond(cond)
    }
}

impl BinOp {
    pub(super) fn lower_ast(ast: ast::BinOp) -> Self {
        match ast {
            ast::BinOp::Arith(arith) => ArithBinOp::lower_ast(arith).into(),
            ast::BinOp::Comp(arith) => CompBinOp::lower_ast(arith).into(),
            ast::BinOp::Logical(arith) => LogicalBinOp::lower_ast(arith).into(),
        }
    }
}

impl ArithBinOp {
    pub(super) fn lower_ast(ast: ast::ArithBinOp) -> Self {
        match ast {
            ast::ArithBinOp::Add(_) => Self::Add,
            ast::ArithBinOp::Sub(_) => Self::Sub,
            ast::ArithBinOp::Mul(_) => Self::Mul,
            ast::ArithBinOp::Div(_) => Self::Div,
            ast::ArithBinOp::Mod(_) => Self::Rem,
            ast::ArithBinOp::Pow(_) => Self::Pow,
            ast::ArithBinOp::LShift(_) => Self::LShift,
            ast::ArithBinOp::RShift(_) => Self::RShift,
            ast::ArithBinOp::BitAnd(_) => Self::BitAnd,
            ast::ArithBinOp::BitOr(_) => Self::BitOr,
            ast::ArithBinOp::BitXor(_) => Self::BitXor,
            ast::ArithBinOp::Range(_) => Self::Range,
        }
    }
}

impl CompBinOp {
    pub(super) fn lower_ast(ast: ast::CompBinOp) -> Self {
        match ast {
            ast::CompBinOp::Eq(_) => Self::Eq,
            ast::CompBinOp::NotEq(_) => Self::NotEq,
            ast::CompBinOp::Lt(_) => Self::Lt,
            ast::CompBinOp::LtEq(_) => Self::LtEq,
            ast::CompBinOp::Gt(_) => Self::Gt,
            ast::CompBinOp::GtEq(_) => Self::GtEq,
        }
    }
}

impl LogicalBinOp {
    pub(super) fn lower_ast(ast: ast::LogicalBinOp) -> Self {
        match ast {
            ast::LogicalBinOp::And(_) => Self::And,
            ast::LogicalBinOp::Or(_) => Self::Or,
        }
    }
}

impl UnOp {
    fn lower_ast(ast: ast::UnOp) -> Self {
        match ast {
            ast::UnOp::Plus(_) => Self::Plus,
            ast::UnOp::Minus(_) => Self::Minus,
            ast::UnOp::Not(_) => Self::Not,
            ast::UnOp::BitNot(_) => Self::BitNot,
            ast::UnOp::Mut(_) => Self::Mut,
            ast::UnOp::MaybeMut(_) => Self::MaybeMut,
            ast::UnOp::Ref(_) => Self::Ref,
            ast::UnOp::Deref(_) => Self::Deref,
        }
    }
}

impl MatchArm {
    fn lower_ast(ctxt: &mut BodyCtxt<'_, '_>, ast: ast::MatchArm) -> Self {
        let saved_local_len = ctxt.local_binders.len();
        let pat = Pat::lower_ast_opt(ctxt, ast.pat());
        let body = Expr::push_to_body_opt(ctxt, ast.body());
        ctxt.local_binders.truncate(saved_local_len);
        Self { pat, body }
    }

    fn lower_arm_list(ctxt: &mut BodyCtxt<'_, '_>, arms: ast::MatchArmList, out: &mut Vec<Self>) {
        for child in arms.syntax().children() {
            if let Some(arm) = ast::MatchArm::cast(child.clone()) {
                out.push(Self::lower_ast(ctxt, arm));
            } else if let Some(hole) = ast::QuoteHoleArm::cast(child) {
                if let Some(common::generation::FrozenHoleValue::Code(code)) =
                    ctxt.f_ctxt.current_hole(hole.syntax().text_range())
                {
                    Self::lower_code_into(ctxt, &code, hole.syntax().text_range(), out);
                } else {
                    ctxt.f_ctxt.record_generation_error(
                        hole.syntax().text_range(),
                        "match-arm quotation hole requires Code<Arm> splice",
                    );
                }
            }
        }
    }

    fn lower_code_into(
        ctxt: &mut BodyCtxt<'_, '_>,
        code: &common::generation::FrozenCode,
        origin_range: parser::TextRange,
        out: &mut Vec<Self>,
    ) {
        use common::generation::{FrozenCode, FrozenCodeKind, FrozenHoleValue};
        match code {
            FrozenCode::Empty { .. } => {}
            FrozenCode::Concat {
                kind: FrozenCodeKind::Arm,
                parts,
            } => {
                for part in parts {
                    Self::lower_code_into(ctxt, part, origin_range, out);
                }
            }
            FrozenCode::Template {
                kind: FrozenCodeKind::Arm,
                quote_file,
                quote_range,
                producer_module,
                producer_block,
                holes,
                ..
            } => {
                let (quote, mut frame) = ctxt.f_ctxt.resolve_quote_template(
                    quote_file,
                    *quote_range,
                    *producer_module,
                    *producer_block,
                    true,
                    holes.clone(),
                );
                ctxt.validate_frame_open_names(&mut frame);
                ctxt.f_ctxt.quote_frames.push(frame);
                if let Some(arm_list) = quote.arm_list() {
                    Self::lower_arm_list(ctxt, arm_list, out);
                } else if let Some(block) = quote.body() {
                    for stmt in block.stmts() {
                        if let ast::StmtKind::Expr(expr_stmt) = stmt.kind()
                            && let Some(expr) = expr_stmt.expr()
                            && let ast::ExprKind::QuoteHole(hole) = expr.kind()
                            && let Some(FrozenHoleValue::Code(nested)) =
                                ctxt.f_ctxt.current_hole(hole.syntax().text_range())
                        {
                            Self::lower_code_into(ctxt, &nested, hole.syntax().text_range(), out);
                        } else {
                            ctxt.f_ctxt.record_generation_error(
                                stmt.syntax().text_range(),
                                "match-arm quotation requires match arms",
                            );
                        }
                    }
                } else {
                    ctxt.f_ctxt.record_generation_error(
                        *quote_range,
                        "match-arm quotation requires match arms",
                    );
                }
                ctxt.f_ctxt.quote_frames.pop();
            }
            _ => {
                ctxt.f_ctxt.record_generation_error(
                    origin_range,
                    "match-arm quotation hole requires Code<Arm> splice",
                );
            }
        }
    }
}

impl<'db> CallArg<'db> {
    /// Lowers an argument list; a list splice `${..xs}` stands for each of its
    /// expressions, unlabeled.
    fn lower_args(ctxt: &mut BodyCtxt<'_, 'db>, args: Option<ast::CallArgList>) -> Vec<Self> {
        let mut out = Vec::new();
        for arg in args.into_iter().flatten() {
            match arg.expr() {
                Some(elem) if arg.label().is_none() => {
                    let mut exprs = Vec::new();
                    Expr::lower_list_elem_into(ctxt, elem, &mut exprs);
                    out.extend(exprs.into_iter().map(|expr| Self { label: None, expr }));
                }
                _ => out.push(Self::lower_ast(ctxt, arg)),
            }
        }
        out
    }

    fn lower_ast(ctxt: &mut BodyCtxt<'_, 'db>, ast: ast::CallArg) -> Self {
        let label = ctxt
            .f_ctxt
            .lower_name(ast.label(), ast.label_hole())
            .to_opt();
        let expr = Expr::push_to_body_opt(ctxt, ast.expr());
        Self { label, expr }
    }
}

impl<'db> Field<'db> {
    fn lower_ast(ctxt: &mut BodyCtxt<'_, 'db>, ast: ast::RecordField) -> Self {
        let expr = Expr::push_to_body_opt(ctxt, ast.expr());
        let label = if let Some(hole) = ast.label_hole() {
            let (label, splice) = ctxt
                .f_ctxt
                .lower_record_field_label(hole.syntax().text_range());
            if let Some(splice) = splice {
                ctxt.reflected_fields.initializers.insert(expr, splice);
            }
            label.to_opt()
        } else {
            ast.label()
                .map(|label| IdentId::lower_token(ctxt.f_ctxt, label))
        };
        Self { label, expr }
    }
}
