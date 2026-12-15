use parser::ast;
use salsa::SalsaValue;

use super::{
    body_source_map, define_lazy_span_node,
    transition::{ChainInitiator, ResolvedOrigin, SpanTransitionChain},
};
use crate::{
    SpannedHirDb,
    hir_def::{Body, PatId},
    span::{LazyLitSpan, path::LazyPathSpan},
};

define_lazy_span_node!(LazyPatSpan, ast::Pat,);
impl<'db> LazyPatSpan<'db> {
    pub fn new(body: Body<'db>, pat: PatId) -> Self {
        let root = PatRoot { pat, body };
        Self(SpanTransitionChain::new(root))
    }

    pub fn into_path_pat(self) -> LazyPathPatSpan<'db> {
        LazyPathPatSpan(self.0)
    }

    pub fn into_lit_pat(self) -> LazyLitPatSpan<'db> {
        LazyLitPatSpan(self.0)
    }

    pub fn into_path_tuple_pat(self) -> LazyPathTuplePatSpan<'db> {
        LazyPathTuplePatSpan(self.0)
    }

    pub fn into_record_pat(self) -> LazyRecordPatSpan<'db> {
        LazyRecordPatSpan(self.0)
    }
}

define_lazy_span_node!(
    LazyLitPatSpan,
    ast::LitPat,
    @node {
        (lit, lit, LazyLitSpan),
    }
);

define_lazy_span_node!(
    LazyPathPatSpan,
    ast::PathPat,
    @token {
        (mut_token, mut_token),
    }

    @node {
        (path, path, LazyPathSpan),
    }
);

define_lazy_span_node!(
    LazyPathTuplePatSpan,
    ast::PathTuplePat,
    @node {
        (path, path, LazyPathSpan),
    }
);

define_lazy_span_node!(
    LazyRecordPatSpan,
    ast::RecordPat,
    @node {
        (path, path, LazyPathSpan),
        (fields, fields, LazyRecordPatFieldListSpan),
    }
);

define_lazy_span_node!(
    LazyRecordPatFieldListSpan,
    ast::RecordPatFieldList,
    @idx {
        (field, LazyRecordPatFieldSpan),
    }
);

define_lazy_span_node!(
    LazyRecordPatFieldSpan,
    ast::RecordPatField,
    @token {
        (name, name),
    }
);

impl<'db> LazyRecordPatFieldSpan<'db> {
    /// For a lowered field, use its own source even if a spread supplied it.
    pub(crate) fn for_lowered(
        db: &'db dyn crate::HirDb,
        body: Body<'db>,
        pat: PatId,
        parent: PatId,
        index: usize,
    ) -> Self {
        Self(SpanTransitionChain::new(RecordFieldRoot::new(
            db, body, pat, parent, index,
        )))
    }
}

// Keep the fallback coordinates out of PatRoot. Every lazy span carries a
// ChainRoot, even on paths that never need to resolve a record pattern.
#[salsa::interned]
#[derive(Debug)]
pub(crate) struct RecordFieldRoot<'db> {
    #[returns(copy)]
    pub(crate) body: Body<'db>,
    #[returns(copy)]
    pat: PatId,
    #[returns(copy)]
    parent: PatId,
    #[returns(copy)]
    index: usize,
}

impl ChainInitiator for RecordFieldRoot<'_> {
    fn init(&self, db: &dyn SpannedHirDb) -> ResolvedOrigin {
        let body = self.body(db);
        let pat = self.pat(db);
        let source_map = body_source_map(db, body);
        let fields = &source_map.record_pat_fields;
        if fields.node_to_source.get(pat).is_none() {
            use parser::ast::prelude::*;
            return PatRoot {
                body,
                pat: self.parent(db),
            }
            .init(db)
            .map(|node| {
                ast::RecordPat::cast(node)?
                    .fields()?
                    .into_iter()
                    .nth(self.index(db))
                    .map(|field| field.syntax().clone().into())
            });
        }
        ResolvedOrigin::resolve_with_quote_mods(
            db,
            body,
            fields.node_to_source(pat),
            fields.node_to_quote_mod(pat),
            &source_map.quote_mods,
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, SalsaValue)]
pub(crate) struct PatRoot<'db> {
    pat: PatId,
    pub(crate) body: Body<'db>,
}

impl ChainInitiator for PatRoot<'_> {
    fn init(&self, db: &dyn SpannedHirDb) -> ResolvedOrigin {
        let source_map = body_source_map(db, self.body);
        let origin = source_map.pat_map.node_to_source(self.pat);
        let node_quote_mod = source_map.pat_map.node_to_quote_mod(self.pat);
        ResolvedOrigin::resolve_with_quote_mods(
            db,
            self.body,
            origin,
            node_quote_mod,
            &source_map.quote_mods,
        )
    }
}
