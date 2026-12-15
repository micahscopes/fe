use common::diagnostics::Span;
use parser::ast::{self, AstPtr, SyntaxNodePtr, prelude::*};
use salsa::SalsaValue;

use crate::{
    HirDb, SpannedHirDb,
    core::hir_def::{
        Body, Const, Contract, Enum, Func, Impl, ImplTrait, Mod, StaticAssert, Struct, TopLevelMod,
        Trait, TypeAlias, TypeFnDef, Use, scope_graph::ScopeId,
    },
    core::lower::top_mod_ast,
};

pub mod attr;
pub mod expr;
pub mod item;
pub mod params;
pub mod pat;
pub mod path;
pub mod stmt;
pub mod types;
pub mod use_tree;

pub(crate) mod transition;

pub mod lazy_spans {
    pub use super::{
        DynLazySpan, LazyLitSpan, LazySpan, LazySpanAtom,
        attr::{
            LazyAttrArgListSpan, LazyAttrArgSpan, LazyAttrListSpan, LazyAttrSpan,
            LazyDocCommentAttrSpan, LazyNormalAttrSpan,
        },
        expr::{
            LazyAssignExprSpan, LazyAugAssignExprSpan, LazyBinExprSpan, LazyCallArgListSpan,
            LazyCallArgSpan, LazyCallExprSpan, LazyCastExprSpan, LazyExprSpan, LazyFieldExprSpan,
            LazyFieldListSpan, LazyFieldSpan, LazyLitExprSpan, LazyMatchArmListSpan,
            LazyMatchArmSpan, LazyMatchExprSpan, LazyMethodCallExprSpan, LazyPathExprSpan,
            LazyRecordInitExprSpan, LazyUnExprSpan, LazyWithExprSpan, LazyWithParamListSpan,
            LazyWithParamSpan,
        },
        item::{
            LazyBodySpan, LazyConstSpan, LazyContractInitSpan, LazyContractRecvSpan,
            LazyContractSpan, LazyEnumSpan, LazyFieldDefListSpan, LazyFieldDefSpan,
            LazyFuncSignatureSpan, LazyFuncSpan, LazyImplSpan, LazyImplTraitSpan, LazyItemSpan,
            LazyModSpan, LazyRecvArmListSpan, LazyRecvArmSpan, LazyStaticAssertSpan,
            LazyStructSpan, LazyTopModSpan, LazyTraitSpan, LazyTypeAliasSpan,
            LazyTypeFnArmListSpan, LazyTypeFnArmPatSpan, LazyTypeFnArmSpan, LazyTypeFnBodySpan,
            LazyTypeFnMatchSpan, LazyTypeFnRetKindSpan, LazyTypeFnSpan, LazyUseSpan,
            LazyVariantDefListSpan, LazyVariantDefSpan,
        },
        params::{
            LazyConstGenericParamSpan, LazyFuncParamListSpan, LazyFuncParamSpan,
            LazyGenericArgListSpan, LazyGenericArgSpan, LazyGenericParamListSpan,
            LazyGenericParamSpan, LazyKindBoundSpan, LazyTraitRefSpan, LazyTypeBoundListSpan,
            LazyTypeBoundSpan, LazyTypeGenericArgSpan, LazyUsesClauseSpan, LazyUsesParamListSpan,
            LazyUsesParamSpan, LazyWhereClauseSpan, LazyWherePredicateSpan,
        },
        pat::{
            LazyLitPatSpan, LazyPatSpan, LazyPathPatSpan, LazyPathTuplePatSpan,
            LazyRecordPatFieldListSpan, LazyRecordPatFieldSpan, LazyRecordPatSpan,
        },
        path::{LazyPathSegmentSpan, LazyPathSpan},
        stmt::{LazyLetStmtSpan, LazyStmtSpan},
        types::{
            LazyArrayTypeSpan, LazyModeTypeSpan, LazyPathTypeSpan, LazyPtrTypeSpan,
            LazyTupleTypeSpan, LazyTySpan,
        },
        use_tree::{LazyUseAliasSpan, LazyUsePathSegmentSpan, LazyUsePathSpan},
    };
}

/// This struct represents a dynamic lazy span, which can be converted from all
/// types that implement [`LazySpan`] in this module. We want to avoid `dyn
/// LazySpan` usage because it doesn't implement `Clone` and `Eq` which leads to
/// a lot of difficulties in salsa integration
#[derive(Debug, Clone, PartialEq, Eq, Hash, SalsaValue)]
pub struct DynLazySpan<'db>(pub(super) Option<SpanTransitionChain<'db>>);
impl<'db> DynLazySpan<'db> {
    pub fn invalid() -> Self {
        Self(None)
    }

    pub fn top_mod(&self, db: &'db dyn HirDb) -> Option<TopLevelMod<'db>> {
        self.0.as_ref().map(|chain| chain.top_mod(db))
    }

    /// The HIR scope this span originates from (the item or body the span was
    /// built from), suitable as the "from scope" for visibility checks.
    pub fn scope(&self, db: &'db dyn HirDb) -> Option<ScopeId<'db>> {
        self.0.as_ref().map(|chain| chain.scope(db))
    }
}
impl LazySpan for DynLazySpan<'_> {
    fn resolve(&self, db: &dyn SpannedHirDb) -> Option<Span> {
        self.0
            .as_ref()
            .and_then(|chain| LazySpan::resolve(chain, db))
    }

    fn resolve_for_diagnostic(&self, db: &dyn SpannedHirDb) -> Option<Span> {
        self.0.as_ref()?.resolve_for_diagnostic(db)
    }
}

pub trait SpanDowncast<'db> {
    fn downcast(dyn_span: DynLazySpan<'db>) -> Option<Self>
    where
        Self: Sized;
}

/// The trait provides a way to extract [`Span`](common::diagnostics::Span) from
/// types which don't have a span information directly, but can be resolved into
/// a span lazily.
pub trait LazySpan {
    fn resolve(&self, db: &dyn SpannedHirDb) -> Option<Span>;

    fn resolve_for_diagnostic(&self, db: &dyn SpannedHirDb) -> Option<Span> {
        LazySpan::resolve(self, db)
    }
}

/// Diagnostic rendering preserves the module request of a generated HIR
/// occurrence before the span is reduced to a source location.
pub(crate) trait DiagnosticSpan {
    fn resolve(&self, db: &dyn SpannedHirDb) -> Option<Span>;
}

impl<T: LazySpan> DiagnosticSpan for T {
    fn resolve(&self, db: &dyn SpannedHirDb) -> Option<Span> {
        self.resolve_for_diagnostic(db)
    }
}

pub fn toplevel_ast(db: &dyn SpannedHirDb, item: TopLevelMod) -> HirOrigin<ast::Root> {
    HirOrigin::raw(&top_mod_ast(db, item))
}

pub fn mod_ast<'db>(db: &'db dyn SpannedHirDb, item: Mod<'db>) -> &'db HirOrigin<ast::Mod> {
    item.origin(db)
}

pub fn func_ast<'db>(db: &'db dyn SpannedHirDb, item: Func<'db>) -> &'db HirOrigin<ast::Func> {
    item.origin(db)
}

pub fn struct_ast<'db>(
    db: &'db dyn SpannedHirDb,
    item: Struct<'db>,
) -> &'db HirOrigin<ast::Struct> {
    item.origin(db)
}

pub fn contract_ast<'db>(
    db: &'db dyn SpannedHirDb,
    item: Contract<'db>,
) -> &'db HirOrigin<ast::Contract> {
    item.origin(db)
}

pub fn enum_ast<'db>(db: &'db dyn SpannedHirDb, item: Enum<'db>) -> &'db HirOrigin<ast::Enum> {
    item.origin(db)
}

pub fn type_alias_ast<'db>(
    db: &'db dyn SpannedHirDb,
    item: TypeAlias<'db>,
) -> &'db HirOrigin<ast::TypeAlias> {
    item.origin(db)
}

pub fn type_fn_ast<'db>(
    db: &'db dyn SpannedHirDb,
    item: TypeFnDef<'db>,
) -> &'db HirOrigin<ast::RecursiveTypeFn> {
    item.origin(db)
}

pub fn impl_ast<'db>(db: &'db dyn SpannedHirDb, item: Impl<'db>) -> &'db HirOrigin<ast::Impl> {
    item.origin(db)
}

pub fn trait_ast<'db>(db: &'db dyn SpannedHirDb, item: Trait<'db>) -> &'db HirOrigin<ast::Trait> {
    item.origin(db)
}

pub fn impl_trait_ast<'db>(
    db: &'db dyn SpannedHirDb,
    item: ImplTrait<'db>,
) -> &'db HirOrigin<ast::ImplTrait> {
    item.origin(db)
}

pub fn const_ast<'db>(db: &'db dyn SpannedHirDb, item: Const<'db>) -> &'db HirOrigin<ast::Const> {
    item.origin(db)
}

pub fn static_assert_ast<'db>(
    db: &'db dyn SpannedHirDb,
    item: StaticAssert<'db>,
) -> &'db HirOrigin<ast::StaticAssert> {
    item.origin(db)
}

pub fn use_ast<'db>(db: &'db dyn SpannedHirDb, item: Use<'db>) -> &'db HirOrigin<ast::Use> {
    item.origin(db)
}

pub fn body_ast<'db>(db: &'db dyn SpannedHirDb, item: Body<'db>) -> &'db HirOrigin<ast::Expr> {
    item.origin(db)
}

pub fn body_source_map<'db>(
    db: &'db dyn SpannedHirDb,
    item: Body<'db>,
) -> &'db crate::core::hir_def::BodySourceMap {
    item.source_map(db)
}

/// This enum represents the origin of the HIR node in a file.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum HirOrigin<T>
where
    T: AstNode,
{
    /// The HIR node is created by direct lowering from the corresponding AST.
    Raw(AstPtr<T>),
    /// The HIR node is created by expanding attributes.
    /// The `SyntaxNode` points to the callsite of the attribute.
    Expanded(SyntaxNodePtr),
    /// The HIR node is the result of desugaring in the lower phase from AST to
    /// HIR. e.g., `a += b` is desugared into `a = a + b`.
    Desugared(DesugaredOrigin),

    /// The HIR node is created by the compiler and not directly from the AST.
    /// This is used for nodes that conceptually exist in user code (such as
    /// implicit imports) but don't have a concrete syntax location.
    Synthetic,

    /// The HIR node is created by the compiler and not directly from the AST.
    /// This is only used with `Invalid` nodes that don't have a corresponding
    /// AST node.
    /// e.g., the RHS of `a + ` is represented as `Invalid` node but there is no
    /// corresponding origin.
    #[default]
    None,
}

impl<T> HirOrigin<T>
where
    T: AstNode<Language = parser::FeLang>,
{
    pub(crate) fn raw(ast: &T) -> Self {
        Self::Raw(AstPtr::new(ast))
    }

    pub(crate) fn desugared(origin: impl Into<DesugaredOrigin>) -> Self {
        Self::Desugared(origin.into())
    }

    pub(crate) fn synthetic() -> Self {
        Self::Synthetic
    }
}

impl HirOrigin<ast::Struct> {
    /// The syntax range a struct item was written as (raw struct, `#[abi]`,
    /// `#[error]`, `#[event]`, or `msg` variant).
    pub(crate) fn authored_range(&self, root: &parser::SyntaxNode) -> Option<parser::TextRange> {
        match self {
            Self::Raw(ptr) => Some(ptr.syntax_node_ptr().text_range()),
            Self::Desugared(DesugaredOrigin::AbiStruct(origin)) => {
                Some(origin.abi_struct.syntax_node_ptr().text_range())
            }
            Self::Desugared(DesugaredOrigin::Error(origin)) => {
                Some(origin.error_struct.syntax_node_ptr().text_range())
            }
            Self::Desugared(DesugaredOrigin::Event(origin)) => {
                Some(origin.event_struct.syntax_node_ptr().text_range())
            }
            Self::Desugared(DesugaredOrigin::Msg(origin)) => origin
                .variant(root)
                .map(|variant| variant.syntax().text_range()),
            _ => None,
        }
    }

    /// Whether the struct is an authored declaration in the sense of
    /// [`Self::authored_range`].
    pub(crate) fn is_authored(&self) -> bool {
        matches!(
            self,
            Self::Raw(_)
                | Self::Desugared(
                    DesugaredOrigin::AbiStruct(_)
                        | DesugaredOrigin::Error(_)
                        | DesugaredOrigin::Event(_)
                        | DesugaredOrigin::Msg(MsgDesugared {
                            source: MsgDesugaredSource::Variant(_),
                            ..
                        })
                )
        )
    }
}

/// This enum represents the origin of the HIR node which is desugared into
/// other HIR node kinds.
#[derive(Debug, Clone, PartialEq, Eq, Hash, derive_more::From)]
pub enum DesugaredOrigin {
    /// The HIR node is the result of desugaring a AST use.
    /// In HIR lowering, nested use tree is flattened into a single use path.
    Use(UseDesugared),
    /// The HIR node is the result of desugaring a `msg` block.
    /// `msg` blocks are desugared into modules containing structs and trait impls.
    Msg(MsgDesugared),
    /// The HIR node is the result of desugaring a `#[event]` struct.
    Event(EventDesugared),
    /// The HIR node is the result of desugaring a `#[error]` struct.
    Error(ErrorDesugared),
    /// The HIR node is the result of desugaring an `#[abi]` struct.
    AbiStruct(AbiStructDesugared),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GeneratedOrigin {
    Msg,
    Event,
    Error,
    AbiStruct,
}

impl GeneratedOrigin {
    pub fn reports_body_errors(self) -> bool {
        false
    }

    pub fn const_diag_label(self) -> Option<&'static str> {
        match self {
            Self::Msg => None,
            Self::Event => Some("generated `#[event]` implementation"),
            Self::Error => Some("generated `#[error]` implementation"),
            Self::AbiStruct => Some("generated `#[abi]` implementation"),
        }
    }
}

impl<T> HirOrigin<T>
where
    T: AstNode,
{
    pub fn generated(&self) -> Option<GeneratedOrigin> {
        match self {
            Self::Desugared(DesugaredOrigin::Msg(_)) => Some(GeneratedOrigin::Msg),
            Self::Desugared(DesugaredOrigin::Event(_)) => Some(GeneratedOrigin::Event),
            Self::Desugared(DesugaredOrigin::Error(_)) => Some(GeneratedOrigin::Error),
            Self::Desugared(DesugaredOrigin::AbiStruct(_)) => Some(GeneratedOrigin::AbiStruct),
            Self::Raw(_)
            | Self::Expanded(_)
            | Self::Desugared(DesugaredOrigin::Use(_))
            | Self::Synthetic
            | Self::None => None,
        }
    }
}

/// Tracks the origin of HIR nodes desugared from a `msg` block.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MsgDesugared {
    pub file: common::file::File,
    pub source: MsgDesugaredSource,
    pub focus: MsgDesugaredFocus,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MsgDesugaredSource {
    Block(AstPtr<ast::Msg>),
    Variant(AstPtr<ast::MsgVariant>),
}

impl MsgDesugared {
    pub fn is_variant(&self) -> bool {
        matches!(self.source, MsgDesugaredSource::Variant(_))
    }

    pub(crate) fn variant(&self, root: &parser::SyntaxNode) -> Option<ast::MsgVariant> {
        let MsgDesugaredSource::Variant(ptr) = &self.source else {
            return None;
        };
        ast::MsgVariant::cast(ptr.syntax_node_ptr().try_to_node(root)?)
    }
}

pub(crate) fn msg_selector_range(variant: &ast::MsgVariant) -> parser::TextRange {
    use parser::ast::AttrListOwner as _;
    if let Some(attr_list) = variant.attr_list() {
        for attr in attr_list {
            if let ast::AttrKind::Normal(normal) = attr.kind()
                && let Some(path) = normal.path()
                && path.text() == "selector"
            {
                return attr.syntax().text_range();
            }
        }
    }
    variant
        .name()
        .map_or_else(|| variant.syntax().text_range(), |name| name.text_range())
}

/// Specifies which part of a desugared msg block to point to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MsgDesugaredFocus {
    /// Point to the entire msg block or variant.
    #[default]
    Block,
    /// Point to the variant name.
    VariantName,
    /// Point to the selector attribute value (if any).
    Selector,
}

/// Tracks the origin of HIR nodes desugared from an `#[event]` struct.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EventDesugared {
    /// The original `struct` AST node annotated with `#[event]`.
    pub event_struct: AstPtr<ast::Struct>,
}

/// Tracks the origin of HIR nodes desugared from an `#[error]` struct.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ErrorDesugared {
    /// The original `struct` AST node annotated with `#[error]`.
    pub error_struct: AstPtr<ast::Struct>,
}

/// Tracks the origin of HIR nodes desugared from an `#[abi]` struct.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AbiStructDesugared {
    /// The original `struct` AST node annotated with `#[abi]`.
    pub abi_struct: AstPtr<ast::Struct>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UseDesugared {
    pub root: AstPtr<ast::Use>,
    pub path: Vec<AstPtr<ast::UsePathSegment>>,
    pub alias: Option<AstPtr<ast::UseAlias>>,
    focus: DesugaredUseFocus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum DesugaredUseFocus {
    Root,
    Path,
    Alias,
}

impl UseDesugared {
    pub(super) fn new(ast: &ast::Use) -> Self {
        Self {
            root: AstPtr::new(ast),
            path: vec![],
            alias: None,
            focus: DesugaredUseFocus::Root,
        }
    }

    pub(super) fn add_alias(&mut self, alias: &ast::UseAlias) {
        self.alias = Some(AstPtr::new(alias))
    }

    pub(super) fn push_seg(&mut self, seg: &ast::UsePathSegment) {
        self.path.push(AstPtr::new(seg));
    }
}

use transition::define_lazy_span_node;

use self::transition::SpanTransitionChain;

define_lazy_span_node!(LazySpanAtom);
impl<'db> LazySpanAtom<'db> {
    pub(super) fn into_lit_span(self) -> LazyLitSpan<'db> {
        LazyLitSpan(self.0)
    }
}
define_lazy_span_node!(LazyLitSpan);
