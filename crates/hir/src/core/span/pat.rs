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
        let root = PatRoot {
            pat,
            body,
            field: None,
        };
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
    pub(crate) fn for_lowered(body: Body<'db>, pat: PatId, parent: PatId, index: usize) -> Self {
        Self(SpanTransitionChain::new(PatRoot {
            body,
            pat,
            field: Some((parent, index)),
        }))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, SalsaValue)]
pub(crate) struct PatRoot<'db> {
    pat: PatId,
    pub(crate) body: Body<'db>,
    field: Option<(PatId, usize)>,
}

impl ChainInitiator for PatRoot<'_> {
    fn init(&self, db: &dyn SpannedHirDb) -> ResolvedOrigin {
        let source_map = body_source_map(db, self.body);
        if let Some((parent, index)) = self.field {
            let fields = &source_map.record_pat_fields;
            if fields.node_to_source.get(self.pat).is_none() {
                use parser::ast::prelude::*;
                return Self {
                    body: self.body,
                    pat: parent,
                    field: None,
                }
                .init(db)
                .map(|node| {
                    ast::RecordPat::cast(node)?
                        .fields()?
                        .into_iter()
                        .nth(index)
                        .map(|field| field.syntax().clone().into())
                });
            }
            return ResolvedOrigin::resolve_with_quote_mods(
                db,
                self.body,
                fields.node_to_source(self.pat),
                fields.node_to_quote_mod(self.pat),
                &source_map.quote_mods,
            );
        }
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
