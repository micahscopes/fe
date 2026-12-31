use parser::ast;

use super::{define_lazy_span_node, path::LazyPathSpan};
use crate::span::{LazyLitSpan, LazySpanAtom};

/// Use the original attribute list index, including doc comments. A generated
/// function's ordinary span belongs to its request, so look up the innermost
/// quote first when pointing to an attribute or an argument key.
pub(crate) fn function_attr<'db>(
    db: &'db dyn crate::SpannedHirDb,
    func: crate::hir_def::Func<'db>,
    index: usize,
    key: Option<usize>,
) -> Option<common::diagnostics::Span> {
    use super::{HirOrigin, LazySpan};
    use common::diagnostics::{Span, SpanKind};

    if matches!(func.origin(db), HirOrigin::Expanded(_))
        && let Some(source) = func
            .scope()
            .scope_graph(db)
            .quoted_attrs
            .get(&(func, index))
    {
        let range = key
            .and_then(|i| *source.keys.get(i)?)
            .unwrap_or(source.range);
        return Some(Span {
            file: source.file,
            range,
            kind: SpanKind::Original,
        });
    }
    let attr = func.span().attributes().attr(index).into_normal_attr();
    match key {
        Some(i) => attr.args().arg(i).key().resolve(db),
        None => attr.resolve(db),
    }
}

define_lazy_span_node!(
    LazyAttrListSpan,
    ast::AttrList,
    @idx {
        (attr, LazyAttrSpan),
    }
);

define_lazy_span_node!(LazyAttrSpan);
impl<'db> LazyAttrSpan<'db> {
    pub fn into_normal_attr(self) -> LazyNormalAttrSpan<'db> {
        LazyNormalAttrSpan(self.0)
    }

    pub fn into_doc_comment_attr(self) -> LazyDocCommentAttrSpan<'db> {
        LazyDocCommentAttrSpan(self.0)
    }
}

define_lazy_span_node!(
    LazyNormalAttrSpan,
    ast::NormalAttr,
    @node {
        (path, path, LazyPathSpan),
        (args, args, LazyAttrArgListSpan),
    }
);

define_lazy_span_node!(
    LazyDocCommentAttrSpan,
    ast::DocCommentAttr,
    @token {
        (doc, doc),
    }
);

define_lazy_span_node!(
    LazyAttrArgListSpan,
    ast::AttrArgList,
    @idx {
        (arg, LazyAttrArgSpan),
    }
);

define_lazy_span_node!(
    LazyAttrArgSpan,
    ast::AttrArg,
    @node {
        (key, key, LazyPathSpan),
        (value, value_node, LazyAttrArgValueSpan),
    }
);

define_lazy_span_node!(LazyAttrArgValueSpan, ast::AttrArgValue);
impl<'db> LazyAttrArgValueSpan<'db> {
    pub fn lit(self) -> LazyLitSpan<'db> {
        LazyLitSpan(self.0)
    }
    pub fn ident(self) -> LazySpanAtom<'db> {
        LazySpanAtom(self.0)
    }
}
