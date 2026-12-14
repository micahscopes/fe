//! Output HIR is built from the original checked quote syntax, never from an
//! emitted source string. Provider evaluation has completed before this query.
use super::FileLowerCtxt;
use crate::hir_def::{QuotedPathOrigin, TopLevelMod};
use common::generation::{FrozenCode, FrozenCodeKind, FrozenHoleValue, GenerationDestination};
use parser::ast::{self, prelude::*};

#[derive(Debug, Clone, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub struct GenerationLoweringError {
    pub file: common::file::File,
    pub primary_range: parser::TextRange,
    pub message: String,
    pub request: Option<(parser::TextRange, GenerationDestination)>,
}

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
}

impl QuotedMember {
    /// The item form of this member; a shape has none.
    pub(super) fn item_kind(&self) -> Option<ast::ItemKind> {
        match self {
            Self::Item(item) => item.kind(),
            Self::Shape(_) => None,
        }
    }

    pub(super) fn syntax(&self) -> &parser::SyntaxNode {
        match self {
            Self::Item(item) => item.syntax(),
            Self::Shape(shape) => shape.syntax(),
        }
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
        QuotedMember::Item(item) => {
            if let Some(ast::ItemKind::Func(function)) = item.kind()
                && function.body().is_none()
            {
                ctxt.record_generation_error(
                    function.syntax().text_range(),
                    "a generated module function requires a body",
                );
            } else {
                crate::hir_def::ItemKind::lower_ast(ctxt, item);
            }
        }
        QuotedMember::Shape(shape) => ctxt.record_generation_error(
            shape.syntax().text_range(),
            "an associated shape belongs inside a trait or implementation",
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
