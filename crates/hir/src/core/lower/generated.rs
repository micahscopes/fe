//! Output HIR is built from the original checked quote syntax, never from an
//! emitted source string. Provider evaluation has completed before this query.
use super::{FileLowerCtxt, body::BodyCtxt};
use crate::hir_def::{IdentId, QuotedPathOrigin, TopLevelMod, TrackedItemId};
use common::generation::{
    FrozenCode, FrozenCodeKind, FrozenHoleValue, RequestSite, ScopedBindingKind,
};
use parser::ast::{self, prelude::*};

#[derive(Debug, Clone, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub struct GenerationLoweringError {
    pub file: common::file::File,
    pub primary_range: parser::TextRange,
    pub message: String,
    pub request: Option<RequestSite>,
}

#[derive(Clone)]
pub(crate) struct ActiveQuoteFrame<'db> {
    pub(super) frame_id: usize,
    pub(super) quote_top_mod: TopLevelMod<'db>,
    pub(super) quote_range: parser::TextRange,
    /// Where the quotation was written; its free names resolve there.
    pub(super) producer: crate::hir_def::AuthoredScope<'db>,
    pub(super) is_sub_quote: bool,
    /// Members keep their public/local binder names but resolve free names in
    /// the spliced template's producer, not the containing quote's producer.
    pub(super) is_member_quote: bool,
    pub(super) open_names: Vec<(String, parser::TextRange)>,
    pub(super) bound_names: rustc_hash::FxHashSet<String>,
    pub(super) reported_open_names: rustc_hash::FxHashSet<String>,
    /// The open names of a where fragment that a binder of the template which
    /// splices it declares (a generic parameter): they name that binder where
    /// the fragment is spliced, so they are not resolved at the producer.
    pub(super) destination_names: rustc_hash::FxHashSet<String>,
    pub(super) holes: Vec<(parser::TextRange, FrozenHoleValue)>,
    /// The type arguments a generic function was instantiated with, by the
    /// names of its type parameters, for a type quotation written in it.
    pub(super) captures: Vec<(String, common::generation::FrozenTy)>,
}

impl<'db> ActiveQuoteFrame<'db> {
    pub(super) fn path_origin(&self) -> QuotedPathOrigin<'db> {
        QuotedPathOrigin {
            producer: self.producer,
            range: self.quote_range,
            frame_id: self.frame_id,
        }
    }
}

/// A member written in a member quotation: an item, or an associated shape,
/// which has no module item form.
pub(super) enum QuotedMember {
    Item(ast::Item),
    Shape(ast::TraitShapeItem),
    Associated(ast::TraitItem),
}

impl QuotedMember {
    /// The item form of this member; a shape has none.
    pub(super) fn item_kind(&self) -> Option<ast::ItemKind> {
        match self {
            Self::Item(item) => item.kind(),
            Self::Shape(_) | Self::Associated(_) => None,
        }
    }

    pub(super) fn syntax(&self) -> &parser::SyntaxNode {
        match self {
            Self::Item(item) => item.syntax(),
            Self::Shape(shape) => shape.syntax(),
            Self::Associated(item) => item.syntax(),
        }
    }
}

pub(super) struct ScopedBinding<'db> {
    kind: ScopedBindingKind,
    identity: usize,
    declared_in: Option<TrackedItemId<'db>>,
}

impl<'db> FileLowerCtxt<'db> {
    fn enter_scoped_binding(&mut self, kind: ScopedBindingKind) {
        let identity = self.next_quote_frame_id();
        self.scoped_bindings.push(ScopedBinding {
            kind,
            identity,
            declared_in: None,
        });
    }

    fn leave_scoped_binding(&mut self) -> bool {
        self.scoped_bindings
            .pop()
            .is_some_and(|binding| binding.declared_in.is_some())
    }

    pub(super) fn lower_receiver_items(
        &mut self,
        range: Option<parser::TextRange>,
        lower: impl FnOnce(&mut Self),
    ) {
        let diagnostics_before = self.diagnostics.len();
        self.enter_scoped_binding(ScopedBindingKind::Receiver);
        lower(self);
        if !self.leave_scoped_binding() && self.diagnostics.len() == diagnostics_before {
            let range = range
                .or_else(|| self.quote_frames.last().map(|frame| frame.quote_range))
                .or_else(|| {
                    self.module_request
                        .or(self.derive_header)
                        .map(RequestSite::display_range)
                })
                .unwrap_or_else(|| parser::TextRange::empty(0.into()));
            self.record_generation_error(
                range,
                "closed receiver binding did not declare a receiver arm parameter",
            );
        }
    }

    pub(super) fn lower_receiver_binding(
        &mut self,
        depth: usize,
        label: &str,
        declaration: bool,
        receiver_site: Option<(TrackedItemId<'db>, bool)>,
        range: parser::TextRange,
    ) -> Option<IdentId<'db>> {
        let binding = self
            .scoped_bindings
            .iter_mut()
            .rev()
            .nth(depth)
            .filter(|binding| binding.kind == ScopedBindingKind::Receiver);
        let Some((binding, (receiver, in_pattern))) = binding.zip(receiver_site) else {
            self.record_generation_error(range, "receiver binding is outside its receiver");
            return None;
        };
        if declaration && in_pattern && binding.declared_in.is_none() {
            binding.declared_in = Some(receiver);
        } else if declaration || in_pattern || binding.declared_in != Some(receiver) {
            self.record_generation_error(
                range,
                "receiver binding must be declared once and may only be used in that receiver arm",
            );
            return None;
        }
        let identity = binding.identity;
        Some(IdentId::for_scoped_binding(
            self.db(),
            label.to_owned(),
            receiver,
            identity,
        ))
    }

    pub(super) fn lower_local_binding(
        &mut self,
        depth: usize,
        label: &str,
        owner: TrackedItemId<'db>,
        declaration: bool,
        range: parser::TextRange,
    ) -> Option<IdentId<'db>> {
        let binding = self
            .scoped_bindings
            .iter_mut()
            .rev()
            .nth(depth)
            .filter(|binding| binding.kind == ScopedBindingKind::Local);
        let Some(binding) = binding else {
            self.record_generation_error(range, "local binding is outside its statement scope");
            return None;
        };
        if declaration && binding.declared_in.is_none() {
            binding.declared_in = Some(owner);
        } else if declaration || binding.declared_in != Some(owner) {
            self.record_generation_error(
                range,
                "local binding must be declared once before it is used",
            );
            return None;
        }
        let identity = binding.identity;
        Some(IdentId::for_scoped_binding(
            self.db(),
            label.to_owned(),
            owner,
            identity,
        ))
    }
}

/// Lower member code into the already-entered destination declaration, in
/// order. Each template resolves its free names in its own producer; nested
/// `Code<Item>` holes splice their members in place; any other block statement
/// is reported rather than dropped.
fn lower_member_code<'db>(
    ctxt: &mut FileLowerCtxt<'db>,
    value: &FrozenCode,
    lower: &mut dyn FnMut(&mut FileLowerCtxt<'db>, QuotedMember),
) {
    match value {
        FrozenCode::BindScoped {
            binder: ScopedBindingKind::Receiver,
            body,
        } if body.kind() == FrozenCodeKind::Item => {
            ctxt.lower_receiver_items(None, |ctxt| lower_member_code(ctxt, body, lower));
        }
        FrozenCode::Empty {
            kind: FrozenCodeKind::Item,
        } => {}
        FrozenCode::Template {
            kind: FrozenCodeKind::Item,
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
                false,
                holes.clone(),
            );
            frame.is_member_quote = true;
            ctxt.quote_frames.push(frame);
            if let Some(items) = quote.item_list() {
                for child in items.syntax().children() {
                    if let Some(item) = ast::Item::cast(child.clone()) {
                        lower(ctxt, QuotedMember::Item(item));
                    } else if let Some(shape) = ast::TraitShapeItem::cast(child.clone()) {
                        lower(ctxt, QuotedMember::Shape(shape));
                    } else if let Some(member) = ast::TraitItem::cast(child.clone()) {
                        lower(ctxt, QuotedMember::Associated(member));
                    } else if let Some(hole) = ast::QuoteHole::cast(child.clone()) {
                        lower_member_hole(ctxt, hole, lower);
                    } else {
                        ctxt.record_generation_error(
                            child.text_range(),
                            "this quotation child is not supported in this member list",
                        );
                    }
                }
            } else if let Some(block) = quote.body() {
                for child in block.syntax().children() {
                    if let Some(item) = ast::Item::cast(child.clone()) {
                        lower(ctxt, QuotedMember::Item(item));
                    } else if let Some(stmt) = ast::Stmt::cast(child)
                        && let ast::StmtKind::Expr(expr) = stmt.kind()
                        && let Some(expr) = expr.expr()
                        && let ast::ExprKind::QuoteHole(hole) = expr.kind()
                        && let Some(FrozenHoleValue::Code(nested)) =
                            ctxt.current_hole(hole.syntax().text_range())
                    {
                        lower_member_code(ctxt, &nested, lower);
                    } else {
                        ctxt.record_generation_error(
                            *quote_range,
                            "member quotation requires function, constant, type, or shape declarations",
                        );
                    }
                }
            }
            ctxt.pop_quote_frame();
        }
        FrozenCode::Concat {
            kind: FrozenCodeKind::Item,
            parts,
        } => {
            for part in parts {
                lower_member_code(ctxt, part, lower);
            }
        }
        _ => ctxt.record_generation_error(
            ctxt.quote_frames
                .last()
                .map_or_else(|| parser::TextRange::empty(0.into()), |f| f.quote_range),
            "member quotation requires Code<Item>",
        ),
    }
}

/// Install the returned items in the authored module's already-entered scope.
pub(super) fn lower_generated_module_items<'db>(ctxt: &mut FileLowerCtxt<'db>, code: &FrozenCode) {
    lower_member_code(ctxt, code, &mut lower_generated_module_member);
}

pub(super) fn lower_generated_module_member<'db>(
    ctxt: &mut FileLowerCtxt<'db>,
    member: QuotedMember,
) {
    match member {
        QuotedMember::Item(item) => crate::hir_def::ItemKind::lower_ast(ctxt, item),
        member => ctxt.record_generation_error(
            member.syntax().text_range(),
            "an associated member belongs inside a trait or implementation",
        ),
    }
}

/// Lower an explicit derive's output as members of its authored header. The
/// header owns the implementation's identity, binders, and requirements; the
/// provider supplies every member, which ordinary impl conformance then admits
/// or rejects as a whole, as for a handwritten impl.
pub(super) fn lower_derive_members<'db>(
    ctxt: &mut FileLowerCtxt<'db>,
    code: &FrozenCode,
    lower: &mut dyn FnMut(&mut FileLowerCtxt<'db>, QuotedMember),
) {
    if code.kind() != FrozenCodeKind::Item {
        ctxt.record_generation_error(
            parser::TextRange::empty(0.into()),
            "a derived implementation requires Code<Item> members",
        );
        return;
    }
    lower_member_code(ctxt, code, lower);
}

/// Copy members into the already-entered destination declaration. A nested
/// template owns its source/hole frame, but never changes the destination scope.
pub(super) fn lower_member_hole<'db>(
    ctxt: &mut FileLowerCtxt<'db>,
    hole: ast::QuoteHole,
    lower: &mut dyn FnMut(&mut FileLowerCtxt<'db>, QuotedMember),
) {
    if let Some(FrozenHoleValue::Code(value)) = ctxt.current_hole(hole.syntax().text_range()) {
        lower_member_code(ctxt, &value, lower);
    } else {
        ctxt.record_generation_error(
            hole.syntax().text_range(),
            "member quotation hole requires Code<Item>",
        );
    }
}

/// A declaration list can lower directly into its file or into an active body.
pub(super) trait DeclarationContext<'db> {
    fn file_context(&mut self) -> &mut FileLowerCtxt<'db>;
}

impl<'db> DeclarationContext<'db> for FileLowerCtxt<'db> {
    fn file_context(&mut self) -> &mut FileLowerCtxt<'db> {
        self
    }
}

impl<'db> DeclarationContext<'db> for BodyCtxt<'_, 'db> {
    fn file_context(&mut self) -> &mut FileLowerCtxt<'db> {
        self.f_ctxt
    }
}

/// Lower complete elements in destination order. Each fragment contributes
/// its own writer frame while the destination retains its enclosing scope.
pub(super) fn lower_declaration_elements<
    'db,
    C: DeclarationContext<'db>,
    T: AstNode<Language = parser::FeLang>,
>(
    ctxt: &mut C,
    list: &parser::SyntaxNode,
    kind: FrozenCodeKind,
    lower: &mut dyn FnMut(&mut C, T),
) {
    for element in list.children().filter_map(ast::DeclListElement::cast) {
        match element {
            ast::DeclListElement::Element(element) => lower(ctxt, element),
            ast::DeclListElement::Spread(hole) => lower_declaration_spread(ctxt, hole, kind, lower),
        }
    }
}

pub(super) fn lower_declaration_spread<
    'db,
    C: DeclarationContext<'db>,
    T: AstNode<Language = parser::FeLang>,
>(
    ctxt: &mut C,
    hole: ast::QuoteHole,
    kind: FrozenCodeKind,
    lower: &mut dyn FnMut(&mut C, T),
) {
    let range = hole.syntax().text_range();
    match ctxt.file_context().current_hole(range) {
        Some(FrozenHoleValue::Code(code)) => {
            lower_declaration_code(ctxt, &code, kind, range, lower)
        }
        _ => ctxt
            .file_context()
            .record_generation_error(range, "expected a declaration list splice"),
    }
}

fn lower_declaration_code<
    'db,
    C: DeclarationContext<'db>,
    T: AstNode<Language = parser::FeLang>,
>(
    ctxt: &mut C,
    code: &FrozenCode,
    kind: FrozenCodeKind,
    range: parser::TextRange,
    lower: &mut dyn FnMut(&mut C, T),
) {
    if code.kind() != kind {
        ctxt.file_context()
            .record_generation_error(range, "declaration list splice has the wrong list category");
        return;
    }
    match code {
        FrozenCode::BindScoped { binder, body }
            if matches!(
                (binder, kind),
                (ScopedBindingKind::Receiver, FrozenCodeKind::RecvArms)
                    | (ScopedBindingKind::Local, FrozenCodeKind::Stmts)
            ) =>
        {
            let file = ctxt.file_context();
            let diagnostics_before = file.diagnostics.len();
            file.enter_scoped_binding(*binder);
            lower_declaration_code(ctxt, body, kind, range, lower);
            let file = ctxt.file_context();
            let declared = file.leave_scoped_binding();
            if !declared && file.diagnostics.len() == diagnostics_before {
                let message = match binder {
                    ScopedBindingKind::Receiver => {
                        "closed receiver binding did not declare a receiver arm parameter"
                    }
                    ScopedBindingKind::Local => {
                        "closed local binding did not declare a statement local"
                    }
                };
                file.record_generation_error(range, message);
            }
        }
        FrozenCode::Empty { .. } => {}
        FrozenCode::Concat { parts, .. } => {
            for part in parts {
                lower_declaration_code(ctxt, part, kind, range, lower);
            }
        }
        FrozenCode::Template {
            quote_file,
            quote_range,
            producer_module,
            producer_block,
            holes,
            ..
        } => {
            let file = ctxt.file_context();
            let (quote, frame) = file.resolve_quote_template(
                quote_file,
                *quote_range,
                *producer_module,
                *producer_block,
                true,
                holes.clone(),
            );
            file.quote_frames.push(frame);
            if let Some(list) = crate::core::meta::quote_declaration_list(&quote) {
                lower_declaration_elements(ctxt, &list, kind, lower);
            } else {
                ctxt.file_context()
                    .record_generation_error(*quote_range, "expected a declaration list quotation");
            }
            ctxt.file_context().quote_frames.pop();
        }
        _ => ctxt
            .file_context()
            .record_generation_error(range, "expected a declaration list fragment"),
    }
}
