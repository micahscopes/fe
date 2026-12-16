//! Single-database three-stage generation for derive headers.
//!
//! For each standalone file or package (in dependency order):
//! 1. `Stage::InterfaceInput`: select providers once against authored code plus
//!    sealed `Stage::Prepared` dependencies (same-package derive headers remain
//!    pending), and evaluate Stage-1 `Derive::interface` providers.
//! 2. `Stage::ClosedInterface`: install Stage-1 interface equations, verify
//!    interface lowering (associated types and shapes only) and run the ordinary
//!    header/coherence/interface check (`ImplTrait::header_and_interface_diags`)
//!    across the entire unit before any Stage-2 body provider is evaluated.
//! 3. Stage-2 body evaluation and `Stage::Prepared`: evaluate `Derive::derive`
//!    in `Stage::InterfaceInput` (the same authored-plus-sealed-dependency view
//!    and exact provider selected in Stage 1, keyed 1-to-1 by `(Url, RequestSite)`
//!    request identity). The returned definitions consume the fixed interfaces
//!    and pass ordinary member conformance in `Stage::Prepared` before the
//!    completed plans are kept. An error clears the unit's generated plans.

use std::collections::HashSet;

use crate::DriverDataBase;
use common::{
    InputDb,
    diagnostics::{
        CompleteDiagnostic, DiagnosticPass, GlobalErrorCode, LabelStyle, Severity, Span, SpanKind,
        SubDiagnostic,
    },
    file::File,
    generation::{FrozenCode, FrozenGenerationRequest, RequestSite},
    ingot::{IngotKind, Stage},
};
use hir::{
    analysis::{
        diagnostics::DiagnosticVoucher,
        name_resolution::diagnostics::PENDING_MODULE_ERROR_CODE,
        semantic::{
            CtfeError, EvalFailure, EvalOutcome, PackageEvidence, SemConstValue, SemOrigin,
            access::EvaluationTrust,
            diagnostics::{SemanticDiagnosticSpan, span_for_origin_from_body},
        },
        ty::{
            corelib::resolve_lib_type_path,
            ty_check::{
                AuthoredOperation, BodyOwner, check_func_body, check_impl_trait_const_bodies,
            },
            ty_def::{ConstAbort, TyId},
        },
    },
    core::meta::{NativeDeriveProvider, NativeDeriveProviderError, TypeHandle},
    hir_def::{Expr, HirIngot, ImplTrait, ItemKind, Partial},
    span::LazySpan,
};
use parser::ast::{self, prelude::*};
use salsa::plumbing::AsId;

#[derive(Clone, Debug)]
pub struct GenerationError {
    pub file: url::Url,
    pub cause: String,
    details: Box<GenerationErrorDetails>,
}

#[derive(Clone, Debug, Default)]
struct GenerationErrorDetails {
    range: parser::TextRange,
    related: Vec<(url::Url, parser::TextRange, String)>,
    request: Option<RequestKey>,
    independent: Vec<GenerationError>,
    operation: Option<AuthoredOperation>,
    diagnostics: Vec<CompleteDiagnostic>,
    authored: Option<CompleteDiagnostic>,
    declaration_diagnostic: bool,
    additional_requests: Vec<RequestKey>,
    dependency_blocked: bool,
}

impl std::fmt::Display for GenerationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}..{}: {}",
            self.file,
            u32::from(self.range().start()),
            u32::from(self.range().end()),
            self.cause
        )
    }
}

fn format_location(db: &DriverDataBase, url: &url::Url, range: parser::TextRange) -> String {
    db.workspace()
        .get(db, url)
        .and_then(|file| {
            let text = file.text(db);
            let before = text.get(..usize::from(range.start()))?;
            let line = before.matches('\n').count() + 1;
            let column = before
                .rsplit('\n')
                .next()
                .map_or(0, |last| last.chars().count())
                + 1;
            Some(format!("{url}:{line}:{column}"))
        })
        .unwrap_or_else(|| {
            format!(
                "{url}:{}..{}",
                u32::from(range.start()),
                u32::from(range.end())
            )
        })
}

impl GenerationError {
    pub fn simple(file: url::Url, range: parser::TextRange, cause: String) -> Self {
        Self {
            file,
            cause,
            details: Box::new(GenerationErrorDetails {
                range,
                ..Default::default()
            }),
        }
    }

    pub fn range(&self) -> parser::TextRange {
        self.details.range
    }

    pub fn related(&self) -> &[(url::Url, parser::TextRange, String)] {
        &self.details.related
    }

    /// The requesting header, when the failure is shown at a different site.
    pub fn related_request(&self) -> Option<(&url::Url, parser::TextRange)> {
        self.details
            .request
            .as_ref()
            .filter(|request| {
                request.url != self.file || request.site.display_range() != self.range()
            })
            .map(|request| (&request.url, request.site.display_range()))
    }

    fn for_request(mut self, url: url::Url, site: RequestSite) -> Self {
        let request = RequestKey { url, site };
        for independent in &mut self.details.independent {
            independent
                .details
                .request
                .get_or_insert_with(|| request.clone());
        }
        self.details.request = Some(request);
        self
    }

    fn combine(errors: impl IntoIterator<Item = Self>) -> Option<Self> {
        let mut errors = errors.into_iter();
        let mut first = errors.next()?;
        for mut error in errors {
            let other_errors = std::mem::take(&mut error.details.independent);
            first.details.independent.push(error);
            first.details.independent.extend(other_errors);
        }
        Some(first)
    }

    /// Reports owned by this preparation. A rejected request can also rely
    /// on ordinary declaration diagnostics in its package or dependencies.
    pub fn individual_errors(&self) -> impl Iterator<Item = &Self> {
        std::iter::once(self)
            .chain(&self.details.independent)
            .filter(|error| {
                !error.details.dependency_blocked && !error.details.declaration_diagnostic
            })
    }

    pub fn authored_diagnostic(&self) -> Option<&CompleteDiagnostic> {
        self.details.authored.as_ref()
    }

    fn with_checked_body<'db>(self, db: &'db DriverDataBase, owner: BodyOwner<'db>) -> Self {
        self.with_operation(owner.authored_identity(db).map(AuthoredOperation::Body))
    }

    fn with_operation(mut self, operation: Option<AuthoredOperation>) -> Self {
        self.details.operation = operation;
        self
    }

    pub fn authored_operation(&self) -> Option<&AuthoredOperation> {
        self.details.operation.as_ref()
    }

    pub fn has_structured_diagnostics(&self) -> bool {
        self.authored_diagnostic().is_some()
            || (self.authored_operation().is_some() && !self.details.diagnostics.is_empty())
    }

    /// Merge request context at the boundary shared by package and editor
    /// reporting. Only facts owned by the same authored operation can merge.
    pub fn merged_errors<'a>(errors: impl IntoIterator<Item = &'a Self>) -> Vec<Self> {
        let mut merged = Vec::<Self>::new();
        let mut operations = std::collections::HashMap::<&AuthoredOperation, usize>::new();
        for error in errors.into_iter().flat_map(Self::individual_errors) {
            if let Some(operation) = error.authored_operation()
                && let Some(&index) = operations.get(operation)
            {
                let previous = &mut merged[index];
                previous
                    .details
                    .additional_requests
                    .extend(error.details.request.clone());
                previous
                    .details
                    .additional_requests
                    .extend(error.details.additional_requests.iter().cloned());
                for diagnostic in &error.details.diagnostics {
                    if !previous.details.diagnostics.contains(diagnostic) {
                        previous.details.diagnostics.push(diagnostic.clone());
                    }
                }
                continue;
            }
            if let Some(operation) = error.authored_operation() {
                operations.insert(operation, merged.len());
            }
            let mut error = error.clone();
            error.details.independent.clear();
            merged.push(error);
        }
        merged
    }

    /// Render preparation diagnostics at their source locations.
    pub fn located(&self, db: &DriverDataBase) -> String {
        Self::format_errors(db, Self::merged_errors([self]))
    }

    /// Format previously merged errors, preserving their source order.
    pub fn format_errors(db: &DriverDataBase, errors: impl IntoIterator<Item = Self>) -> String {
        let diagnostics = errors
            .into_iter()
            .flat_map(|error| error.complete_diagnostics(db))
            .collect::<Vec<_>>();
        db.format_ordered_diagnostics(&diagnostics)
            .trim_end()
            .into()
    }

    pub fn complete_diagnostics(&self, db: &DriverDataBase) -> Vec<CompleteDiagnostic> {
        let mut diagnostics = if let Some(authored) = self.authored_diagnostic() {
            vec![authored.clone()]
        } else if self.details.diagnostics.is_empty() {
            vec![self.simple_diagnostic(db)]
        } else {
            self.details.diagnostics.clone()
        };
        let requests = self
            .details
            .request
            .iter()
            .chain(&self.details.additional_requests)
            .collect::<std::collections::BTreeSet<_>>();
        let authored_operation = self.authored_operation().is_some();
        for diagnostic in &mut diagnostics {
            let pending = diagnostic.error_code == PENDING_MODULE_ERROR_CODE;
            if pending {
                diagnostic.error_code = GlobalErrorCode::new(DiagnosticPass::Derive, 0);
            }
            for request in &requests {
                let label = match (pending, request.site) {
                    (true, _) => "generation requested here",
                    (false, RequestSite::Module(_))
                        if request.url != self.file
                            || request.site.display_range() != self.range() =>
                    {
                        "module requested here"
                    }
                    (false, RequestSite::Header(_) | RequestSite::ShortForm { .. })
                        if authored_operation =>
                    {
                        "derive requested here"
                    }
                    _ => continue,
                };
                if let Some(file) = db.workspace().get(db, &request.url) {
                    let span = Span::new(file, request.site.display_range(), SpanKind::Original)
                        .with_generation_request(file, request.site);
                    if !diagnostic.sub_diagnostics.iter().any(|label| {
                        label.span.as_ref().is_some_and(|existing| {
                            existing == &span
                                || (existing.generation_request().is_none()
                                    && !matches!(request.site, RequestSite::ShortForm { .. })
                                    && existing.file == span.file
                                    && existing.range == span.range
                                    && existing.kind == span.kind)
                        })
                    }) {
                        diagnostic.sub_diagnostics.push(SubDiagnostic::new(
                            LabelStyle::Secondary,
                            label.into(),
                            Some(span),
                        ));
                    }
                }
            }
            if !pending
                && !authored_operation
                && self
                    .details
                    .request
                    .as_ref()
                    .is_some_and(|request| !matches!(request.site, RequestSite::Module(_)))
                && let Some((url, range)) = self.related_request()
            {
                let location = format_location(db, url, range);
                diagnostic
                    .notes
                    .push(format!("for the derive requested at {location}"));
            }
        }
        diagnostics
    }

    fn simple_diagnostic(&self, db: &DriverDataBase) -> CompleteDiagnostic {
        let mut lines = self.cause.lines();
        let message = lines.next().unwrap_or_default().to_string();
        let mut notes: Vec<_> = lines.map(str::to_string).collect();
        let mut labels = Vec::new();
        if let Some(file) = db.workspace().get(db, &self.file) {
            let span = Span::new(file, self.range(), SpanKind::Original);
            labels.push(SubDiagnostic::new(
                LabelStyle::Primary,
                String::new(),
                Some(span),
            ));
        } else {
            notes.push(format_location(db, &self.file, self.range()));
        }
        CompleteDiagnostic::new(
            Severity::Error,
            message,
            labels,
            notes,
            GlobalErrorCode::new(DiagnosticPass::Derive, 0),
        )
    }
}

/// An error that generated code reports at a spliced type fragment is located
/// at the text that wrote the fragment, as an error in an item quotation is
/// located at its authored text. The splice stays named in a note.
///
/// Only a label whose span is exactly a type splice that a request fills with a
/// type fragment moves; it moves to the fragment's type, and again when that
/// type is itself a splice of another fragment. The request's frozen plan is the
/// whole of the evidence, so a splice that a different request fills differently
/// is never confused with this one.
fn relocate_into_fragments(
    db: &DriverDataBase,
    request_file: File,
    request_site: RequestSite,
    stage: Stage,
    diagnostic: &mut CompleteDiagnostic,
) -> bool {
    let Some(plan) = common::generation::plans_for(db, request_file, stage)
        .and_then(|plans| plans.members.get(&request_site))
    else {
        return false;
    };
    let derive = plan.derive_members();
    let code = [
        plan.module_items()
            .or_else(|| derive.map(|members| &members.interface)),
        derive.and_then(|members| members.body.as_ref()),
    ];
    let mut relocated = false;
    for label in &mut diagnostic.sub_diagnostics {
        let Some(span) = label.span.as_ref() else {
            continue;
        };
        let Some(url) = span.file.url(db) else {
            continue;
        };
        let mut at = (url, span.range);
        let mut moved = false;
        // A fragment may be a splice of another fragment; the nesting is finite.
        for _ in 0..64 {
            let Some(next) = code
                .into_iter()
                .flatten()
                .find_map(|code| fragment_of_splice(db, code, &at.0, at.1))
            else {
                break;
            };
            at = next;
            moved = true;
        }
        if !moved {
            continue;
        }
        let Some(file) = db.workspace().get(db, &at.0) else {
            continue;
        };
        let original = span.clone();
        label.span = Some(Span::new(file, at.1, SpanKind::Original));
        relocated = true;
        if let Some(original_file) = original.file.url(db) {
            diagnostic.notes.push(format!(
                "the fragment is spliced at {}",
                format_location(db, &original_file, original.range)
            ));
        }
    }
    relocated
}

/// Relocate a diagnostic with one known module request. For diagnostics
/// naming several requests, each label would need its own occurrence identity.
pub(crate) fn relocate_module_fragments(
    db: &DriverDataBase,
    stage: Stage,
    diagnostic: &mut CompleteDiagnostic,
) {
    let mut requests = diagnostic
        .sub_diagnostics
        .iter()
        .filter(|label| !label.is_primary())
        .filter_map(|label| label.span.as_ref()?.generation_request())
        .filter(|(_, site)| matches!(site, RequestSite::Module(_)));
    if let (Some((file, site)), None) = (requests.next(), requests.next()) {
        relocate_into_fragments(db, file, site, stage, diagnostic);
    }
}

/// The type that wrote the fragment which `code` splices at the hole at `range`
/// of `url`, if there is one.
fn fragment_of_splice(
    db: &DriverDataBase,
    code: &FrozenCode,
    url: &url::Url,
    range: parser::TextRange,
) -> Option<(url::Url, parser::TextRange)> {
    use common::generation::{FrozenCodeKind, FrozenHoleValue};
    match code {
        FrozenCode::BindScoped { body, .. } => fragment_of_splice(db, body, url, range),
        FrozenCode::Concat { parts, .. } => parts
            .iter()
            .find_map(|part| fragment_of_splice(db, part, url, range)),
        FrozenCode::InitList(items) => items
            .iter()
            .find_map(|item| fragment_of_splice(db, item, url, range)),
        FrozenCode::Template {
            quote_file,
            quote_range,
            holes,
            ..
        } => {
            if quote_file == url && quote_range.contains_range(range) {
                let quote = quote_at(db, quote_file, *quote_range)?;
                let hole_nodes = quote
                    .syntax()
                    .descendants()
                    .filter(|node| {
                        matches!(
                            node.kind(),
                            parser::SyntaxKind::QuoteHole
                                | parser::SyntaxKind::QuoteHoleExpr
                                | parser::SyntaxKind::QuoteHolePat
                                | parser::SyntaxKind::QuoteHoleArm
                                | parser::SyntaxKind::QuoteHoleType
                        )
                    })
                    .collect::<Vec<_>>();
                for (node, value) in hole_nodes.iter().zip(holes) {
                    if node.text_range() != range {
                        continue;
                    }
                    if let FrozenHoleValue::Code(FrozenCode::Template {
                        kind: FrozenCodeKind::Ty,
                        quote_file: fragment_file,
                        quote_range: fragment_range,
                        ..
                    }) = value
                    {
                        let fragment = quote_at(db, fragment_file, *fragment_range)?;
                        let ty = fragment.type_list()?.into_iter().next()?;
                        return Some((fragment_file.clone(), ty.syntax().text_range()));
                    }
                }
            }
            holes.iter().find_map(|value| match value {
                FrozenHoleValue::Code(nested) => fragment_of_splice(db, nested, url, range),
                _ => None,
            })
        }
        _ => None,
    }
}

/// The quotation written at `range` of `url`.
fn quote_at(
    db: &DriverDataBase,
    url: &url::Url,
    range: parser::TextRange,
) -> Option<ast::QuoteExpr> {
    let file = db.workspace().get(db, url)?;
    let parsed = hir::lower::parse_file_impl(db, db.top_mod(file));
    parser::SyntaxNode::new_root(parsed.root.clone())
        .descendants()
        .filter_map(ast::QuoteExpr::cast)
        .find(|quote| quote.syntax().text_range() == range)
}

const BLOCKED_PROVIDER: &str = "it depends on a value that is not known where the header is written, such as a const parameter of a generic header";

fn diagnostic_error(
    db: &DriverDataBase,
    diagnostics: &[CompleteDiagnostic],
    mut fallback: GenerationError,
) -> GenerationError {
    if let Some(span) = diagnostics
        .iter()
        .find_map(|diagnostic| diagnostic.first_span())
    {
        fallback.file = span.file.url(db).unwrap_or(fallback.file);
        fallback.details.range = span.range;
    }
    for diag in diagnostics {
        for sub in &diag.sub_diagnostics {
            if let Some(span) = &sub.span
                && let Some(url) = span.file.url(db)
                && (url != fallback.file || span.range != fallback.range())
            {
                let message = if sub.message.is_empty() {
                    &diag.message
                } else {
                    &sub.message
                };
                fallback
                    .details
                    .related
                    .push((url, span.range, message.clone()));
            }
        }
    }
    let details = diagnostics
        .iter()
        .flat_map(|diagnostic| {
            std::iter::once(diagnostic.message.clone())
                .chain(
                    diagnostic
                        .sub_diagnostics
                        .iter()
                        .map(|label| label.message.clone()),
                )
                .chain(diagnostic.notes.iter().cloned())
        })
        .filter(|message| !message.is_empty())
        .collect::<Vec<_>>()
        .join("; ");
    if !details.is_empty() && details != fallback.cause {
        fallback.cause = format!("{}: {details}", fallback.cause);
    }
    for diagnostic in diagnostics {
        if !fallback.details.diagnostics.contains(diagnostic) {
            fallback.details.diagnostics.push(diagnostic.clone());
        }
    }
    fallback
}

fn body_diagnostics(
    db: &DriverDataBase,
    function: hir::hir_def::Func<'_>,
) -> Vec<CompleteDiagnostic> {
    check_func_body(db, function)
        .0
        .iter()
        .map(|diagnostic| diagnostic.to_complete(db))
        .collect()
}

fn body_errors(db: &DriverDataBase, function: hir::hir_def::Func<'_>) -> Vec<CompleteDiagnostic> {
    body_diagnostics(db, function)
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect()
}

fn in_embedded_library<'db>(db: &'db DriverDataBase, owner: BodyOwner<'db>) -> bool {
    common::stdlib::is_embedded_builtin(owner.scope().ingot(db).base(db))
}

struct PendingErrorText {
    code_num: u16,
    headline: &'static str,
    read_label: &'static str,
    request_label: &'static str,
    note: &'static str,
}

fn two_span_pending_error<'db>(
    db: &'db DriverDataBase,
    read_span: Option<Span>,
    request: hir::hir_def::ImplTrait<'db>,
    text: PendingErrorText,
    fallback: GenerationError,
) -> GenerationError {
    let request_span = request.span().resolve(db);
    let mut subs = Vec::new();
    if let Some(span) = read_span {
        subs.push(SubDiagnostic::new(
            common::diagnostics::LabelStyle::Primary,
            text.read_label.to_string(),
            Some(span),
        ));
    }
    if let Some(span) = request_span {
        subs.push(SubDiagnostic::new(
            common::diagnostics::LabelStyle::Secondary,
            text.request_label.to_string(),
            Some(span),
        ));
    }
    let diag = CompleteDiagnostic::new(
        Severity::Error,
        text.headline.to_string(),
        subs,
        vec![text.note.to_string()],
        GlobalErrorCode::new(DiagnosticPass::SemanticAccess, text.code_num),
    );
    diagnostic_error(
        db,
        &[diag],
        GenerationError {
            cause: text.headline.to_string(),
            ..fallback
        },
    )
}

/// A provider's first call supplies the inputs to the failing evaluation.
fn provider_input_span<'db>(
    db: &'db DriverDataBase,
    owner: BodyOwner<'db>,
    origin: SemOrigin<'db>,
) -> Option<(Span, &'static str)> {
    let body = owner.body(db)?;
    let SemOrigin::Expr(expr) = origin else {
        return None;
    };
    let args = match expr.data(db, body) {
        Partial::Present(Expr::Call(_, args) | Expr::MethodCall(_, _, _, args)) => args,
        _ => return None,
    };
    if let [arg] = args.as_slice() {
        return Some((
            arg.expr.span(body).resolve(db)?,
            "provider input supplied here",
        ));
    }
    Some((expr.span(body).resolve(db)?, "provider called helper here"))
}

fn evaluation_error<'db>(
    db: &'db DriverDataBase,
    mut owner: BodyOwner<'db>,
    error: &CtfeError<'db>,
    fallback: GenerationError,
    site: RequestSite,
) -> GenerationError {
    let provider_owner = owner;
    let first_call = match error {
        CtfeError::CalleeError { origin, .. } => Some(*origin),
        _ => None,
    };
    let mut error = error;
    let mut library_call = None;
    while let CtfeError::CalleeError {
        origin,
        callee,
        source,
    } = error
    {
        let callee_owner = callee.key(db).owner(db);
        if library_call.is_none() && in_embedded_library(db, callee_owner) {
            library_call = Some((owner, *origin));
        }
        owner = callee_owner;
        error = source;
    }
    if let BodyOwner::Func(function, _) = owner {
        let complete = body_diagnostics(db, function);
        if complete
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
        {
            return diagnostic_error(
                db,
                &complete,
                GenerationError {
                    cause: "authored const helper diagnostics".into(),
                    ..fallback
                },
            )
            .with_checked_body(db, owner);
        }
    }

    let resolve_origin_span = |owner: BodyOwner<'db>, origin: SemOrigin<'db>| {
        let (owner, origin) = match library_call {
            Some(call) if in_embedded_library(db, owner) => call,
            _ => (owner, origin),
        };
        span_for_origin_from_body(db, owner.body(db), origin)
    };

    if let CtfeError::PendingModule {
        origin,
        cause,
        read,
    } = error
    {
        let dependency_span = read.as_ref().and_then(|span| span.resolve(db));
        let read_span = resolve_origin_span(owner, *origin).or_else(|| dependency_span.clone());
        let dependency_span = dependency_span.filter(|dependency| {
            read_span.as_ref().is_some_and(|primary| {
                primary.file != dependency.file || primary.range != dependency.range
            })
        });
        let mut labels = vec![
            SubDiagnostic::new(
                LabelStyle::Primary,
                "this read depends on generation".into(),
                read_span,
            ),
            SubDiagnostic::new(
                LabelStyle::Secondary,
                "this module request is pending".into(),
                cause.request.span().resolve(db),
            ),
        ];
        if let Some(dependency_span) = dependency_span {
            labels.push(SubDiagnostic::new(
                LabelStyle::Secondary,
                "this field type depends on the pending module".into(),
                Some(dependency_span),
            ));
        }
        labels.extend(cause.imports.iter().map(|import| {
            SubDiagnostic::new(
                LabelStyle::Secondary,
                "the pending name can reach this scope through this import".into(),
                import.span().resolve(db),
            )
        }));
        return diagnostic_error(
            db,
            &[CompleteDiagnostic::new(
                Severity::Error,
                "generation depends on pending module".into(),
                labels,
                Vec::new(),
                PENDING_MODULE_ERROR_CODE,
            )],
            fallback,
        );
    }

    if let CtfeError::PendingProvider { origin, request } = error {
        let read_span = resolve_origin_span(owner, *origin);
        return two_span_pending_error(
            db,
            read_span,
            *request,
            PendingErrorText {
                code_num: 24,
                headline: "cannot read an unfinished sibling derive interface during provider execution",
                read_label: "demanded read of unfinished derive property occurs here",
                request_label: "derive interface is not finished yet at this header",
                note: "defer this read to the generated body, or author the associated type explicitly",
            },
            fallback,
        );
    }

    if let CtfeError::DeclaredOnly { origin, request } = error {
        let read_span = resolve_origin_span(owner, *origin);
        return two_span_pending_error(
            db,
            read_span,
            *request,
            PendingErrorText {
                code_num: 23,
                headline: "cannot evaluate an ungenerated member of a sibling derive during provider execution",
                read_label: "call or read of ungenerated derive member occurs here",
                request_label: "derive body is not generated yet at this header",
                note: "defer this call to the generated body, or author the implementation explicitly",
            },
            fallback,
        );
    }

    if let CtfeError::BodyCheckFailed { diagnostic, .. } = error {
        let complete = diagnostic.diag(db).to_complete(db);
        return diagnostic_error(
            db,
            &[complete],
            GenerationError {
                cause: "authored provider evaluation failed".into(),
                ..fallback
            },
        );
    }

    if matches!(site, RequestSite::Module(_))
        && let CtfeError::Aborted {
            origin,
            abort: ConstAbort::PanicWithValue(_),
            payload,
        } = error
    {
        let cause = match payload {
            Some(payload) => format!("provider evaluation panicked with value {payload}"),
            None => "provider evaluation panicked with a value (payload omitted)".into(),
        };
        let primary = resolve_origin_span(owner, *origin);
        let mut labels = vec![SubDiagnostic::new(
            LabelStyle::Primary,
            String::new(),
            primary.clone(),
        )];
        if let Some((span, label)) =
            provider_input_span(db, provider_owner, first_call.unwrap_or(*origin))
            && primary.as_ref() != Some(&span)
        {
            labels.push(SubDiagnostic::new(
                LabelStyle::Secondary,
                label.into(),
                Some(span),
            ));
        }
        let diagnostic = CompleteDiagnostic::new(
            Severity::Error,
            cause,
            labels,
            vec![],
            GlobalErrorCode::new(DiagnosticPass::Derive, 0),
        );
        return diagnostic_error(db, &[diagnostic], fallback);
    }

    let (origin, cause) = match error {
        CtfeError::AssertionFailed { origin, message } => {
            let mut cause = "assertion failed during provider evaluation".to_string();
            if let Some(message) = message {
                cause.push('\n');
                cause.push_str(message);
            }
            cause.push_str("\nMake this condition true for the requesting type.");
            (*origin, cause)
        }
        CtfeError::Aborted { origin, abort, .. } => (
            *origin,
            format!(
                "provider evaluation {}. Return item code on this path.",
                abort.reason(db)
            ),
        ),
        CtfeError::DivisionByZero { origin } => {
            (*origin, "division by zero in const context".to_string())
        }
        CtfeError::ArithmeticOverflow { origin } => {
            (*origin, "arithmetic overflow in const context".to_string())
        }
        CtfeError::NegativeExponent { origin } => (
            *origin,
            "use a nonnegative exponent in const evaluation".into(),
        ),
        CtfeError::InvalidOperation { origin, message } => (*origin, message.clone()),
        CtfeError::OutOfBounds { origin } => {
            (*origin, "constant index outside record or aggregate".into())
        }
        CtfeError::VariantMismatch { origin } => (
            *origin,
            "match the enum value before reading fields of its variant".into(),
        ),
        CtfeError::UninitializedLocal { origin } => (
            *origin,
            "initialize this local before reading it during provider evaluation".into(),
        ),
        CtfeError::NonConstCall { origin, .. } => (
            *origin,
            "cannot call non-const function in const context".to_string(),
        ),
        CtfeError::InvalidBorrow { origin } => (
            *origin,
            "invalid borrow in const evaluation context".to_string(),
        ),
        CtfeError::InvalidProviderUse { origin } => (
            *origin,
            "invalid effect provider use in const context".to_string(),
        ),
        CtfeError::InvalidBody { origin } => (
            *origin,
            "invalid body in const evaluation context".to_string(),
        ),
        CtfeError::NotConstEvaluable { origin } => (
            *origin,
            "expression cannot be evaluated at compile time".to_string(),
        ),
        CtfeError::RecursiveConst { origin } => {
            (*origin, "recursive const evaluation detected".to_string())
        }
        CtfeError::TypingCycle { origin } => (
            *origin,
            "provider evaluation needs a body whose typing depends on this evaluation".to_string(),
        ),
        CtfeError::StepLimitExceeded { origin } => {
            (*origin, "existing CTFE step limit exceeded".into())
        }
        CtfeError::RecursionLimitExceeded { origin } => {
            (*origin, "existing CTFE recursion limit exceeded".into())
        }
        CtfeError::PendingProvider { .. }
        | CtfeError::PendingModule { .. }
        | CtfeError::DeclaredOnly { .. }
        | CtfeError::BodyCheckFailed { .. }
        | CtfeError::CalleeError { .. } => return fallback,
    };

    let mut failure = match resolve_origin_span(owner, origin) {
        Some(span) => GenerationError::simple(
            span.file.url(db).unwrap_or(fallback.file),
            span.range,
            cause,
        ),
        None => GenerationError { cause, ..fallback },
    };
    if let CtfeError::NonConstCall {
        implementation: Some(func),
        ..
    } = error
        && let Some(span) = hir::hir_def::CallableDef::Func(*func)
            .name_span()
            .resolve(db)
        && let Some(file) = span.file.url(db)
    {
        failure.details.related.push((
            file,
            span.range,
            "selected implementation is not a `const fn`".into(),
        ));
    }
    failure
}

struct FileRequests {
    url: url::Url,
    derive_requests: Vec<(ast::ImplTrait, RequestSite, parser::TextRange)>,
    module_requests: Vec<(RequestSite, parser::TextRange)>,
    errors: Vec<GenerationError>,
}

impl FileRequests {
    fn is_empty(&self) -> bool {
        self.derive_requests.is_empty() && self.module_requests.is_empty() && self.errors.is_empty()
    }
}

/// Prepare a single standalone source file in place inside `db`.
///
/// Clears stale generated items for `file` first, then runs Stage 1
/// (`interface`), `Stage::ClosedInterface` verification, Stage 2 (`derive`),
/// and `Stage::Prepared` verification. On failure, generated plans for `file`
/// remain cleared.
pub fn prepare_file(db: &mut DriverDataBase, file: File) -> Result<bool, GenerationError> {
    let url = file.url(db).expect("indexed generation input");
    db.generation_inputs()
        .clear_files(db, std::slice::from_ref(&url));
    let Some(root) = scan_syntax(db, file) else {
        return Ok(false);
    };
    if file
        .containing_ingot(db)
        .is_none_or(|ingot| ingot.kind(db) != IngotKind::StandAlone)
    {
        return Err(GenerationError::simple(
            url,
            parser::TextRange::empty(0.into()),
            "bounded generation requires a standalone source file".into(),
        ));
    }
    let files = [url.clone()];
    let syntaxes = [(url, root)];
    let result = prepare_unit(db, &files, &syntaxes, &files);
    if result.is_err() {
        db.generation_inputs().clear_files(db, &files);
    }
    result
}

struct IngotPlan {
    root: url::Url,
    dependencies: Vec<usize>,
    files: Vec<url::Url>,
    requesting_roots: Vec<url::Url>,
}

fn plan_ingots(db: &DriverDataBase, roots: &[url::Url]) -> Vec<IngotPlan> {
    fn visit<'db>(
        db: &'db DriverDataBase,
        ingot: common::ingot::Ingot<'db>,
        index: &mut std::collections::HashMap<url::Url, usize>,
        in_progress: &mut std::collections::HashSet<url::Url>,
        plans: &mut Vec<IngotPlan>,
    ) -> Option<usize> {
        if ingot.kind(db) == IngotKind::StandAlone
            || common::stdlib::is_embedded_builtin(ingot.base(db))
        {
            return None;
        }
        let base = ingot.base(db).clone();
        if let Some(&done) = index.get(&base) {
            return Some(done);
        }
        if !in_progress.insert(base.clone()) {
            return None;
        }
        let dependencies = ingot
            .resolved_external_ingots(db)
            .iter()
            .filter_map(|(_, dependency)| visit(db, *dependency, index, in_progress, plans))
            .collect();
        let files = ingot
            .files(db)
            .iter()
            .filter(|(_, file)| matches!(file.kind(db), Some(common::file::IngotFileKind::Source)))
            .map(|(url, _)| url.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        plans.push(IngotPlan {
            root: base.clone(),
            dependencies,
            files,
            requesting_roots: Vec::new(),
        });
        let done = plans.len() - 1;
        index.insert(base, done);
        Some(done)
    }

    let mut index = std::collections::HashMap::new();
    let mut in_progress = std::collections::HashSet::new();
    let mut plans = Vec::new();
    for root in roots {
        if let Some(ingot) = db.workspace().containing_ingot(db, root.clone())
            && let Some(index) = visit(db, ingot, &mut index, &mut in_progress, &mut plans)
        {
            let plan = &mut plans[index];
            if !plan.requesting_roots.contains(&plan.root) {
                plan.requesting_roots.push(plan.root.clone());
            }
        }
    }
    // Dependency indices precede the package that uses them. Pass each active
    // application's authority along those edges before preparing any package.
    for index in (0..plans.len()).rev() {
        let (dependencies, plans) = plans.split_at_mut(index);
        let plan = &plans[0];
        for &index in &plan.dependencies {
            let requesting_roots = &mut dependencies[index].requesting_roots;
            for root in &plan.requesting_roots {
                if !requesting_roots.contains(root) {
                    requesting_roots.push(root.clone());
                }
            }
        }
    }
    plans
}

/// Prepare every authored derive request of `roots` and their dependencies in
/// place inside `db`, dependencies first.
///
/// Each package runs Stage 1 (`interface`) in `Stage::InterfaceInput` (seeing
/// authored code plus `Stage::Prepared` sealed dependencies), verifies
/// `Stage::ClosedInterface` lowering and ordinary header/coherence rules, runs
/// Stage 2 (`derive`) in `Stage::InterfaceInput` against the exact Stage-1
/// provider selection, and publishes complete plans to `Stage::Prepared`.
pub fn prepare_ingots(
    db: &mut DriverDataBase,
    roots: &[url::Url],
) -> Result<bool, GenerationError> {
    let mut any_prepared = false;
    let mut errors = Vec::new();
    for (_, result) in prepare_ingots_by_package(db, roots) {
        match result {
            Ok(prepared) => any_prepared |= prepared,
            Err(error) => errors.push(error),
        }
    }
    GenerationError::combine(errors).map_or(Ok(any_prepared), Err)
}

/// Prepare each package at most once and return the outcomes in dependency
/// order. Independent packages can succeed after a different package fails.
pub fn prepare_ingots_by_package(
    db: &mut DriverDataBase,
    roots: &[url::Url],
) -> Vec<(url::Url, Result<bool, GenerationError>)> {
    PackagePreparation::for_roots(db, roots).prepare(db)
}

/// Dependency-ordered preparation for the packages requested together.
pub struct PackagePreparation(Vec<IngotPlan>);

impl PackagePreparation {
    pub fn for_roots(db: &DriverDataBase, roots: &[url::Url]) -> Self {
        Self(plan_ingots(db, roots))
    }

    /// The complete set of source files this preparation may replace.
    pub fn source_urls(&self) -> impl Iterator<Item = &url::Url> {
        self.0.iter().flat_map(|unit| &unit.files)
    }

    pub fn package_urls(&self) -> impl Iterator<Item = &url::Url> {
        self.0.iter().map(|unit| &unit.root)
    }

    /// Restrict the writes to the changed package, packages that depend on it,
    /// and their dependencies. Keep the active requesters of every retained
    /// package from the complete workspace plan.
    pub fn affected_by(self, changed: &url::Url) -> (Self, Vec<url::Url>) {
        let mut included = vec![false; self.0.len()];
        let mut affected = Vec::new();
        for (index, plan) in self.0.iter().enumerate() {
            if &plan.root == changed || plan.dependencies.iter().any(|&index| included[index]) {
                included[index] = true;
                affected.push(plan.root.clone());
            }
        }
        for (index, plan) in self.0.iter().enumerate().rev() {
            if included[index] {
                for &dependency in &plan.dependencies {
                    included[dependency] = true;
                }
            }
        }
        let mut remapped = vec![0; self.0.len()];
        let mut units = Vec::new();
        for (index, mut plan) in self.0.into_iter().enumerate() {
            if included[index] {
                remapped[index] = units.len();
                for dependency in &mut plan.dependencies {
                    *dependency = remapped[*dependency];
                }
                units.push(plan);
            }
        }
        (Self(units), affected)
    }

    pub fn prepare(
        self,
        db: &mut DriverDataBase,
    ) -> Vec<(url::Url, Result<bool, GenerationError>)> {
        let files = self.source_urls().cloned().collect::<Vec<_>>();
        db.generation_inputs().clear_files(db, &files);

        let mut results: Vec<(url::Url, Result<bool, GenerationError>)> = Vec::new();
        for plan in self.0 {
            if plan
                .dependencies
                .iter()
                .any(|&index| results[index].1.is_err())
            {
                let mut blocked = GenerationError::simple(
                    plan.root.clone(),
                    parser::TextRange::empty(0.into()),
                    "a dependency could not be prepared".into(),
                );
                blocked.details.dependency_blocked = true;
                recover_authored_diagnostics(
                    db,
                    &plan.files,
                    UnitProgress::default(),
                    &mut blocked,
                );
                results.push((plan.root, Err(blocked)));
                continue;
            }
            let mut syntaxes = Vec::new();
            for url in &plan.files {
                let file = db
                    .workspace()
                    .get(db, url)
                    .expect("a planned ingot file is in the database");
                if let Some(root) = scan_syntax(db, file) {
                    syntaxes.push((url.clone(), root));
                }
            }
            let outcome = if syntaxes.is_empty() {
                Ok(false)
            } else {
                prepare_unit(db, &plan.files, &syntaxes, &plan.requesting_roots)
            };
            results.push((plan.root, outcome));
        }
        results
    }
}

/// Prepare every authored derive request of `roots` and their dependencies in
/// place, discarding the boolean change flag.
pub fn prepare_ingots_in_place(
    db: &mut DriverDataBase,
    roots: &[url::Url],
) -> Result<(), GenerationError> {
    prepare_ingots(db, roots).map(|_| ())
}

#[cfg(test)]
thread_local! {
    static PREPARATION_PARSE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static MODULE_EVALUATION_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn scan_syntax(db: &dyn InputDb, file: File) -> Option<ast::Root> {
    let root = generation_syntax(db, file).as_ref()?;
    ast::Root::cast(parser::SyntaxNode::new_root(root.clone()))
}

// The authored syntax is shared by every preparation stage. Track the file
// text alone so updates to other files or generated plans do not reparse it.
#[salsa::tracked(returns(ref))]
fn generation_syntax(db: &dyn InputDb, file: File) -> Option<parser::GreenNode> {
    let text = file.text(db);
    if !text.contains("with") {
        return None;
    }
    #[cfg(test)]
    PREPARATION_PARSE_COUNT.set(PREPARATION_PARSE_COUNT.get() + 1);
    let (green, parse_errors) = parser::parse_source_file(text, parser::RecoveryMode::Recover);
    if !parse_errors.is_empty() {
        return None;
    }
    let root = ast::Root::cast(parser::SyntaxNode::new_root(green.clone())).unwrap();
    let has_requests = generation_headers(&root).next().is_some();
    has_requests.then_some(green)
}

enum RequestHeader {
    Derive(ast::ImplTrait),
    Module(ast::Mod),
}

impl RequestHeader {
    fn syntax(&self) -> &parser::SyntaxNode {
        match self {
            Self::Derive(item) => item.syntax(),
            Self::Module(item) => item.syntax(),
        }
    }

    fn provider(&self) -> Option<ast::Path> {
        match self {
            Self::Derive(item) => item.derive_provider(),
            Self::Module(item) => item.generate_provider(),
        }
    }
}

fn generation_headers(root: &ast::Root) -> impl Iterator<Item = (RequestHeader, ast::Path)> {
    root.syntax().descendants().filter_map(|node| {
        let header = if let Some(module) = ast::Mod::cast(node.clone()) {
            RequestHeader::Module(module)
        } else {
            RequestHeader::Derive(ast::ImplTrait::cast(node)?)
        };
        let path = header.provider()?;
        (!header
            .syntax()
            .ancestors()
            .any(|node| ast::QuoteExpr::cast(node).is_some()))
        .then_some((header, path))
    })
}

fn analyze_type_definitions_first<'db>(
    db: &'db DriverDataBase,
    module: hir::hir_def::TopLevelMod<'db>,
) {
    let _ = hir::semantic::ingot_growing_cycles(db, module.ingot(db));
}

fn file_requests(db: &DriverDataBase, file: File, stage: Stage, root: &ast::Root) -> FileRequests {
    let url = file.url(db).expect("indexed generation input");
    let error = |range, cause| GenerationError::simple(url.clone(), range, cause);
    let module = db.top_mod_in(file, stage);
    analyze_type_definitions_first(db, module);
    let mut derive_requests = Vec::new();
    let mut module_requests = Vec::new();
    let mut errors = Vec::new();
    let mut seen = HashSet::new();
    for (header, path) in generation_headers(root) {
        let range = header.syntax().text_range();
        if !hir::core::lower::syntax_item_cfg_holds(db, module, header.syntax()) {
            continue;
        }
        if header
            .syntax()
            .ancestors()
            .any(|node| ast::BlockExpr::cast(node).is_some())
        {
            let cause = match header {
                RequestHeader::Derive(_) => {
                    "a derive header inside a function body is not supported; declare the header in a module"
                }
                RequestHeader::Module(_) => {
                    "a module request must be declared in a module item list"
                }
            };
            errors.push(error(range, cause.into()));
            continue;
        }
        let site = match header {
            RequestHeader::Derive(_) => RequestSite::Header(range),
            RequestHeader::Module(_) => RequestSite::Module(range),
        };
        if !seen.insert(site) {
            errors.push(error(
                range,
                "duplicate generation request identity in file".into(),
            ));
            continue;
        }
        let path_range = path.syntax().text_range();
        match header {
            RequestHeader::Derive(request) => derive_requests.push((request, site, path_range)),
            RequestHeader::Module(_) => module_requests.push((site, path_range)),
        }
    }
    FileRequests {
        url,
        derive_requests,
        module_requests,
        errors,
    }
}

fn check_stage_lowering(
    db: &DriverDataBase,
    unit_files: &[url::Url],
    stage: Stage,
) -> Result<(), GenerationError> {
    let mut errors = Vec::new();
    for url in unit_files {
        let file = db
            .workspace()
            .get(db, url)
            .expect("database keeps every authored file");
        let module = db.top_mod_in(file, stage);
        let _ = module.scope_graph(db);
        errors.extend(
            hir::lower::generation_lowering_errors(db, module)
                .iter()
                .map(|fault| {
                    let error = GenerationError::simple(
                        fault.file.url(db).unwrap_or_else(|| url.clone()),
                        fault.primary_range,
                        fault.message.clone(),
                    );
                    if let Some(site) = fault.request {
                        let mut diagnostic = error.simple_diagnostic(db);
                        let error =
                            if relocate_into_fragments(db, file, site, stage, &mut diagnostic) {
                                diagnostic_error(db, &[diagnostic], error)
                            } else {
                                error
                            };
                        error.for_request(url.clone(), site)
                    } else {
                        error
                    }
                }),
        );
        analyze_type_definitions_first(db, module);
    }
    GenerationError::combine(errors).map_or(Ok(()), Err)
}

struct AdmittedRequest<'db> {
    url: url::Url,
    file: File,
    site: RequestSite,
    header: ImplTrait<'db>,
    provider: NativeDeriveProvider<'db>,
}

fn admit_authored_requests<'db>(
    db: &'db DriverDataBase,
    authored: &[FileRequests],
) -> Result<Vec<AdmittedRequest<'db>>, GenerationError> {
    let mut admitted = Vec::new();
    let mut failures = Vec::new();
    for found in authored {
        failures.extend(found.errors.iter().cloned());
        let error = |range, cause| GenerationError::simple(found.url.clone(), range, cause);
        let authored_file = db
            .workspace()
            .get(db, &found.url)
            .expect("database keeps every authored file");
        let authored_module = db.top_mod_in(authored_file, Stage::InterfaceInput);
        for (request_ast, site, path_range) in &found.derive_requests {
            let (site, path_range) = (*site, *path_range);
            let range = site.display_range();
            let Some(request) =
                hir::core::meta::authored_derive_request(db, authored_module, request_ast)
            else {
                failures.push(error(
                    range,
                    "cannot recover authored derive header identity".into(),
                ));
                continue;
            };
            let provider_ty =
                hir::core::meta::native_derive_provider_type(db, request).map_err(|cause| {
                    provider_error(
                        db,
                        cause,
                        "derive provider path admission failed",
                        error(path_range, String::new()),
                    )
                    .for_request(found.url.clone(), site)
                });
            let target = hir::core::meta::native_derive_target(db, request).map_err(|cause| {
                provider_error(
                    db,
                    cause,
                    "derive target admission failed",
                    error(range, String::new()),
                )
                .for_request(found.url.clone(), site)
            });
            let (provider_ty, target) = match (provider_ty, target) {
                (Ok(provider_ty), Ok(target)) => (provider_ty, target),
                (provider, target) => {
                    failures.extend(provider.err());
                    failures.extend(target.err());
                    continue;
                }
            };
            let provider =
                match hir::core::meta::native_derive_provider(db, request, target, provider_ty) {
                    Ok(provider) => provider,
                    Err(cause) => {
                        failures.push(
                            provider_error(
                                db,
                                cause,
                                "derive provider admission failed",
                                error(path_range, String::new()),
                            )
                            .for_request(found.url.clone(), site),
                        );
                        continue;
                    }
                };
            admitted.push(AdmittedRequest {
                url: found.url.clone(),
                file: authored_file,
                site,
                header: request,
                provider,
            });
        }
    }
    match GenerationError::combine(failures) {
        Some(error) => Err(error),
        None => Ok(admitted),
    }
}

fn evaluate_module_requests(
    db: &DriverDataBase,
    authored: &[FileRequests],
    requesting_roots: &[url::Url],
) -> Result<Vec<FrozenGenerationRequest>, GenerationError> {
    let mut plans = Vec::new();
    let mut failures = Vec::new();
    for found in authored {
        let file = db.workspace().get(db, &found.url).expect("authored file");
        let module = db.top_mod_in(file, Stage::InterfaceInput);
        for &(site, path_range) in &found.module_requests {
            let RequestSite::Module(range) = site else {
                unreachable!("module detection produced a non-module request");
            };
            let result = (|| {
                let error = |range, cause| GenerationError::simple(found.url.clone(), range, cause);
                let header = hir::core::meta::authored_mod(db, module, range)
                    .ok_or_else(|| error(range, "cannot recover authored module request".into()))?;
                let provider =
                    hir::core::meta::native_module_provider(db, header).map_err(|cause| {
                        provider_error(
                            db,
                            cause,
                            "module provider path admission failed",
                            error(path_range, "module provider admission failed".into()),
                        )
                    })?;
                if let Some(failure) = provider_evidence_error(
                    db,
                    header.into(),
                    provider.admission_evidence,
                    requesting_roots,
                    &found.url,
                    site,
                ) {
                    return Err(failure);
                }
                evaluate_provider_instance(
                    db,
                    ProviderEvalRequest {
                        file,
                        header: header.into(),
                        provider_key: provider.key,
                        derive_input: None,
                        site,
                    },
                    requesting_roots,
                )
            })();
            match result {
                Ok(items) => plans.push(FrozenGenerationRequest::module(
                    found.url.clone(),
                    site,
                    items,
                )),
                Err(error) => failures.push(error.for_request(found.url.clone(), site)),
            }
        }
    }
    GenerationError::combine(failures).map_or(Ok(plans), Err)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RequestKey {
    url: url::Url,
    site: RequestSite,
}

impl Ord for RequestKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.url
            .cmp(&other.url)
            .then_with(|| self.site.source_order().cmp(&other.site.source_order()))
    }
}

impl PartialOrd for RequestKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SelectedProviderRecord {
    interface_instance: salsa::Id,
    derive_instance: salsa::Id,
    proof: salsa::Id,
    implementation: hir::analysis::ty::ty_check::AuthoredSyntax,
}

impl SelectedProviderRecord {
    // Both selections come from the same authored input view of this database.
    // Keep the interned identities across publication of the closed interfaces.
    fn new(provider: &NativeDeriveProvider<'_>) -> Self {
        Self {
            interface_instance: provider.interface_provider.as_id(),
            derive_instance: provider.derive_provider.as_id(),
            proof: provider.proof.as_id(),
            implementation: provider.implementation.clone(),
        }
    }
}

fn member_diagnostic(
    db: &DriverDataBase,
    url: &url::Url,
    impl_trait: ImplTrait<'_>,
    context: &str,
    mut diagnostic: CompleteDiagnostic,
) -> GenerationError {
    // The plan is installed here, before diagnostic recovery can clear it.
    let module = impl_trait.top_mod(db);
    let site = hir::core::meta::derive_request_site(db, impl_trait);
    if let Some(site) = site {
        relocate_into_fragments(db, module.file(db), site, module.stage(db), &mut diagnostic);
    } else {
        relocate_module_fragments(db, module.stage(db), &mut diagnostic);
    }
    let range = diagnostic
        .first_span()
        .map_or_else(|| parser::TextRange::empty(0.into()), |span| span.range);
    let error = diagnostic_error(
        db,
        &[diagnostic],
        GenerationError::simple(url.clone(), range, context.into()),
    );
    if let Some(site) = site {
        error.for_request(url.clone(), site)
    } else {
        error
    }
}

fn check_generated_interfaces(
    db: &DriverDataBase,
    unit_files: &[url::Url],
    requesting_roots: &[url::Url],
) -> Result<(), GenerationError> {
    let mut errors = Vec::new();
    let mut requests = Vec::new();
    for url in unit_files {
        let file = db
            .workspace()
            .get(db, url)
            .expect("database keeps every authored file");
        let module = db.top_mod_in(file, Stage::ClosedInterface);
        for &impl_trait in module.all_impl_traits(db) {
            if impl_trait.derive_provider(db).is_some() {
                requests.push((url, impl_trait));
                let (diags, evidence) = impl_trait.check_generated_interface(db);
                errors.extend(
                    diags
                        .into_iter()
                        .filter(|diagnostic| diagnostic.severity() == Severity::Error)
                        .map(|diagnostic| {
                            member_diagnostic(
                                db,
                                url,
                                impl_trait,
                                "derived interface cannot close",
                                diagnostic.to_complete(db),
                            )
                        }),
                );
                if let Some(site) = hir::core::meta::derive_request_site(db, impl_trait) {
                    errors.extend(provider_evidence_error(
                        db,
                        impl_trait.into(),
                        evidence,
                        requesting_roots,
                        url,
                        site,
                    ));
                }
            }
        }
    }
    if !errors.is_empty() {
        // Before discarding the candidate, check the RHS occurrences that
        // ordinary interface conformance would check on the success path.
        for (url, impl_trait) in requests {
            errors.extend(
                impl_trait
                    .diags_rejected_interface_contents(db)
                    .into_iter()
                    .map(|diagnostic| {
                        member_diagnostic(
                            db,
                            url,
                            impl_trait,
                            "derived interface member has errors",
                            diagnostic.to_complete(db),
                        )
                    }),
            );
        }
    }
    GenerationError::combine(errors).map_or(Ok(()), Err)
}

fn check_member_conformance(
    db: &DriverDataBase,
    unit_files: &[url::Url],
    stage: Stage,
) -> Result<(), GenerationError> {
    let checking_body = stage == Stage::Prepared;
    let mut errors = Vec::new();
    let mut completed = Vec::new();
    for url in unit_files {
        let file = db
            .workspace()
            .get(db, url)
            .expect("database keeps every authored file");
        let module = db.top_mod_in(file, stage);
        if !checking_body {
            errors.extend(
                hir::diagnosable::generated_inherent_impl_locality_diags(db, module).map(|diag| {
                    let mut diagnostic = diag.to_complete(db);
                    relocate_module_fragments(db, stage, &mut diagnostic);
                    diagnostic_error(
                        db,
                        &[diagnostic],
                        GenerationError::simple(
                            url.clone(),
                            parser::TextRange::empty(0.into()),
                            "closed interface check failed before body generation".into(),
                        ),
                    )
                }),
            );
        }
        for &impl_trait in module.all_impl_traits(db) {
            let (diags, context) = if checking_body {
                if impl_trait.derive_provider(db).is_none() {
                    continue;
                }
                completed.push((url, impl_trait));
                (
                    impl_trait.completed_member_diags(db).to_vec(),
                    "derived member conformance failed",
                )
            } else {
                (
                    impl_trait.header_and_interface_diags(db).1,
                    "closed interface check failed before body generation",
                )
            };
            errors.extend(
                diags
                    .into_iter()
                    .map(|diagnostic| diagnostic.to_complete(db))
                    .filter(|diagnostic| diagnostic.severity == Severity::Error)
                    .map(|diagnostic| member_diagnostic(db, url, impl_trait, context, diagnostic)),
            );
        }
    }

    if !errors.is_empty() {
        // Recovery only keeps closed interfaces. Preserve diagnostics from the
        // ordinary body checks before the rejected member definitions are removed.
        for (url, impl_trait) in completed {
            let methods = impl_trait
                .methods(db)
                .filter(|method| method.body(db).is_some())
                .flat_map(|method| check_func_body(db, method).0.iter());
            let consts = check_impl_trait_const_bodies(db, impl_trait);
            errors.extend(
                methods
                    .chain(consts)
                    .filter(|diagnostic| diagnostic.severity() == Severity::Error)
                    .map(|diagnostic| {
                        member_diagnostic(
                            db,
                            url,
                            impl_trait,
                            "derived member body has errors",
                            diagnostic.to_complete(db),
                        )
                    }),
            );
        }
    }

    match GenerationError::combine(errors) {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn prepare_unit(
    db: &mut DriverDataBase,
    unit_files: &[url::Url],
    syntaxes: &[(url::Url, ast::Root)],
    requesting_roots: &[url::Url],
) -> Result<bool, GenerationError> {
    let mut progress = UnitProgress::default();
    match prepare_unit_in_stages(db, unit_files, syntaxes, requesting_roots, &mut progress) {
        Ok(prepared) => Ok(prepared),
        Err(mut error) => {
            recover_authored_diagnostics(db, unit_files, progress, &mut error);
            Err(error)
        }
    }
}

#[derive(Default)]
struct UnitProgress {
    headers_checked: bool,
    closed_interfaces: Vec<FrozenGenerationRequest>,
}

fn recover_authored_diagnostics(
    db: &mut DriverDataBase,
    unit_files: &[url::Url],
    progress: UnitProgress,
    error: &mut GenerationError,
) {
    let stage = Stage::Diagnostics {
        headers_checked: progress.headers_checked,
    };
    db.generation_inputs()
        .replace_files(db, unit_files, &progress.closed_interfaces);
    let checked_operations = error
        .individual_errors()
        .filter_map(GenerationError::authored_operation)
        .cloned()
        .collect();
    let mut passes =
        hir::analysis::initialize_analysis_pass_with_checked_operations(checked_operations);
    let mut authored = Vec::new();
    for url in unit_files {
        let file = db
            .workspace()
            .get(db, url)
            .expect("database keeps every authored file");
        let module = db.top_mod_in(file, stage);
        for diagnostic in passes.run_on_module(db, module) {
            let mut complete = diagnostic.to_complete(db);
            if complete.error_code != PENDING_MODULE_ERROR_CODE {
                relocate_module_fragments(db, stage, &mut complete);
                authored.push(recovered_diagnostic(db, url, complete));
            }
        }
    }
    error.details.independent.extend(authored);
    db.generation_inputs().clear_files(db, unit_files);
}

fn recovered_diagnostic(
    db: &DriverDataBase,
    url: &url::Url,
    complete: CompleteDiagnostic,
) -> GenerationError {
    let span = complete.first_span();
    let mut record = GenerationError::simple(
        span.as_ref()
            .and_then(|span| span.file.url(db))
            .unwrap_or_else(|| url.clone()),
        span.map_or_else(|| parser::TextRange::empty(0.into()), |span| span.range),
        db.format_ordered_diagnostics(std::slice::from_ref(&complete)),
    );
    record.details.authored = Some(complete);
    record
}

fn prepare_unit_in_stages(
    db: &mut DriverDataBase,
    unit_files: &[url::Url],
    syntaxes: &[(url::Url, ast::Root)],
    requesting_roots: &[url::Url],
    progress: &mut UnitProgress,
) -> Result<bool, GenerationError> {
    let found_requests = syntaxes
        .iter()
        .map(|(url, root)| {
            let file = db
                .workspace()
                .get(db, url)
                .expect("database keeps every authored file");
            file_requests(db, file, Stage::InterfaceInput, root)
        })
        .collect::<Vec<_>>();

    if found_requests.iter().all(FileRequests::is_empty) {
        return Ok(false);
    }

    // Stage 1: select providers once and evaluate `Derive::interface` in `Stage::InterfaceInput`.
    let mut stage1_by_key: std::collections::BTreeMap<
        RequestKey,
        (SelectedProviderRecord, FrozenCode),
    > = std::collections::BTreeMap::new();
    let mut evaluation_errors = Vec::new();
    {
        let admitted = match admit_authored_requests(db, &found_requests) {
            Ok(admitted) => admitted,
            Err(failure) => {
                evaluation_errors.push(failure);
                Vec::new()
            }
        };
        for request in admitted {
            let key = RequestKey {
                url: request.url,
                site: request.site,
            };
            if let Some(failure) = provider_evidence_error(
                db,
                request.header.into(),
                request.provider.admission_evidence,
                requesting_roots,
                &key.url,
                key.site,
            ) {
                evaluation_errors.push(failure);
                continue;
            }
            let selected = SelectedProviderRecord::new(&request.provider);
            let result = evaluate_provider_instance(
                db,
                ProviderEvalRequest {
                    file: request.file,
                    header: request.header.into(),
                    provider_key: request.provider.interface_provider,
                    derive_input: Some((request.provider.input, request.provider.header_scope)),
                    site: request.site,
                },
                requesting_roots,
            );
            let frozen_interface = match result {
                Ok(code) => code,
                Err(failure) => {
                    evaluation_errors.push(failure.for_request(key.url, key.site));
                    continue;
                }
            };
            if stage1_by_key
                .insert(key.clone(), (selected, frozen_interface))
                .is_some()
            {
                return Err(GenerationError::simple(
                    key.url,
                    key.site.display_range(),
                    "duplicate derive request identity in preparation unit".into(),
                ));
            }
        }
    }
    let module_plans = match evaluate_module_requests(db, &found_requests, requesting_roots) {
        Ok(plans) => plans,
        Err(failure) => {
            evaluation_errors.push(failure);
            Vec::new()
        }
    };
    if let Some(failure) = GenerationError::combine(std::mem::take(&mut evaluation_errors)) {
        return Err(failure);
    }
    let stage1_plans: Vec<FrozenGenerationRequest> = stage1_by_key
        .iter()
        .map(|(key, (_, iface))| {
            FrozenGenerationRequest::with_interface(key.url.clone(), key.site, iface.clone())
        })
        .chain(module_plans.iter().cloned())
        .collect();
    db.generation_inputs()
        .replace_files(db, unit_files, &stage1_plans);

    // Check Stage-1 interface lowering and ordinary header/coherence rules in
    // `Stage::ClosedInterface` before evaluating any Stage-2 body provider.
    check_stage_lowering(db, unit_files, Stage::ClosedInterface)?;
    check_generated_interfaces(db, unit_files, requesting_roots)?;
    progress.headers_checked = true;
    check_member_conformance(db, unit_files, Stage::ClosedInterface)?;
    progress.closed_interfaces = stage1_plans;

    // Stage 2: evaluate `Derive::derive` in `Stage::InterfaceInput` (authored code plus
    // sealed dependencies only, using the exact provider selected in Stage 1 and matched
    // 1-to-1 by `(Url, RequestSite)` request identity). Returned definitions consume the
    // fixed interfaces when lowered and checked in `Stage::Prepared`.
    let stage2_plans: Vec<FrozenGenerationRequest> = {
        let admitted = admit_authored_requests(db, &found_requests)?;
        let mut complete_plans = module_plans;
        for request in admitted {
            let key = RequestKey {
                url: request.url,
                site: request.site,
            };
            let Some((expected_provider, frozen_interface)) = stage1_by_key.remove(&key) else {
                return Err(GenerationError::simple(
                    key.url,
                    key.site.display_range(),
                    "derive request identity changed between interface and body stages".into(),
                ));
            };
            let current_provider = SelectedProviderRecord::new(&request.provider);
            if current_provider != expected_provider {
                return Err(GenerationError::simple(
                    key.url,
                    key.site.display_range(),
                    "derive provider selection changed between interface and body stages".into(),
                ));
            }
            let result = evaluate_provider_instance(
                db,
                ProviderEvalRequest {
                    file: request.file,
                    header: request.header.into(),
                    provider_key: request.provider.derive_provider,
                    derive_input: Some((request.provider.input, request.provider.header_scope)),
                    site: request.site,
                },
                requesting_roots,
            );
            let frozen_body = match result {
                Ok(code) => code,
                Err(failure) => {
                    evaluation_errors.push(failure.for_request(key.url, key.site));
                    continue;
                }
            };
            complete_plans.push(FrozenGenerationRequest::complete(
                key.url,
                key.site,
                frozen_interface,
                frozen_body,
            ));
        }
        if let Some((missing_key, _)) = stage1_by_key.into_iter().next() {
            return Err(GenerationError::simple(
                missing_key.url,
                missing_key.site.display_range(),
                "derive request disappeared between interface and body stages".into(),
            ));
        }
        complete_plans
    };
    if let Some(failure) = GenerationError::combine(evaluation_errors) {
        return Err(failure);
    }

    db.generation_inputs()
        .replace_files(db, unit_files, &stage2_plans);

    // Verify Stage-2 lowering and member conformance before publishing the plan.
    check_stage_lowering(db, unit_files, Stage::Prepared)?;
    check_member_conformance(db, unit_files, Stage::Prepared)?;

    Ok(true)
}

fn first_ill_typed_body<'db>(
    db: &'db DriverDataBase,
    key: hir::analysis::semantic::SemanticInstanceKey<'db>,
) -> Option<(BodyOwner<'db>, Vec<CompleteDiagnostic>)> {
    let mut pending = std::collections::VecDeque::from([key]);
    let mut seen = std::collections::HashSet::new();
    while let Some(key) = pending.pop_front() {
        if !seen.insert(key) {
            continue;
        }
        let owner = key.owner(db);
        let diagnostics = hir::analysis::ty::ty_check::check_body(db, owner)
            .0
            .iter()
            .map(|diagnostic| diagnostic.to_complete(db))
            .collect::<Vec<_>>();
        if diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error)
        {
            let diagnostics = match owner {
                BodyOwner::Func(function, _) => body_diagnostics(db, function),
                BodyOwner::Const(constant) => {
                    hir::analysis::ty::ty_check::check_const_body(db, constant)
                        .0
                        .iter()
                        .map(|diagnostic| diagnostic.to_complete(db))
                        .collect()
                }
                _ => diagnostics,
            };
            return Some((owner, diagnostics));
        }
        let instance = hir::analysis::semantic::SemanticInstance::new(db, key);
        if hir::analysis::semantic::exceeds_instance_limits(db, instance) {
            continue;
        }
        for callee in instance.callees(db) {
            pending.push_back(callee.key);
        }
        pending.extend(instance.implicit_dependencies(db));
    }
    None
}

fn provider_error(
    db: &DriverDataBase,
    cause: NativeDeriveProviderError<'_>,
    target_label: &str,
    fallback: GenerationError,
) -> GenerationError {
    match cause {
        NativeDeriveProviderError::Message(message) => GenerationError {
            cause: message,
            ..fallback
        },
        NativeDeriveProviderError::ModuleWrittenPath(diagnostics) => {
            let complete = diagnostics
                .iter()
                .map(|diag| diag.to_complete(db))
                .collect::<Vec<_>>();
            diagnostic_error(db, &complete, fallback)
        }
        NativeDeriveProviderError::ProviderType { message, span } => {
            let mut error = GenerationError {
                cause: message.into(),
                ..fallback
            };
            if let Some(span) = span.resolve(db) {
                error.file = span.file.url(db).unwrap_or(error.file);
                error.details.range = span.range;
            }
            error
        }
        NativeDeriveProviderError::InvalidProviderDeclaration => {
            let mut error = fallback;
            error.details.declaration_diagnostic = true;
            error
        }
        NativeDeriveProviderError::FamilyFormation {
            operation,
            diagnostic,
        } => {
            let complete = diagnostic.to_complete(db);
            if let Some(operation) = operation {
                diagnostic_error(db, &[complete], fallback).with_operation(Some(operation))
            } else {
                recovered_diagnostic(db, &fallback.file, complete)
            }
        }
        NativeDeriveProviderError::FamilyDeclaration {
            operation,
            diagnostics,
            request,
            request_diagnostics,
        } => {
            let complete: Vec<_> = diagnostics
                .iter()
                .map(|diag| diag.to_complete(db))
                .collect();
            let mut error =
                diagnostic_error(db, &complete, fallback.clone()).with_operation(Some(operation));
            if !request_diagnostics.is_empty() {
                let complete: Vec<_> = request_diagnostics
                    .iter()
                    .map(|diag| diag.to_complete(db))
                    .collect();
                error.details.independent.push(
                    diagnostic_error(db, &complete, fallback)
                        .with_operation(AuthoredOperation::impl_header(db, request)),
                );
            }
            error
        }
        NativeDeriveProviderError::Ambiguous {
            request,
            candidates,
            conflicts,
            reason,
        } => {
            if let Some(error) =
                GenerationError::combine(conflicts.into_iter().map(|(owner, diagnostic)| {
                    diagnostic_error(db, &[diagnostic.to_complete(db)], fallback.clone())
                        .with_operation(Some(owner))
                }))
            {
                return error;
            }

            let mut labels = vec![SubDiagnostic::new(
                LabelStyle::Primary,
                "more than one provider implementation applies here".into(),
                request.span().derive_provider().resolve(db),
            )];
            labels.extend(candidates.iter().map(|candidate| {
                SubDiagnostic::new(
                    LabelStyle::Secondary,
                    "matching provider implementation".into(),
                    candidate.span().ty().resolve(db),
                )
            }));
            let diagnostic = CompleteDiagnostic::new(
                Severity::Error,
                "ambiguous derive provider selection".into(),
                labels,
                reason
                    .map(|reason| {
                        format!(
                            "the requested trait family is refused: {}",
                            reason.to_complete(db).message
                        )
                    })
                    .into_iter()
                    .collect(),
                GlobalErrorCode::new(DiagnosticPass::Derive, 1),
            );
            recovered_diagnostic(db, &fallback.file, diagnostic)
        }
        NativeDeriveProviderError::WrittenPath {
            request,
            diagnostics,
        } => {
            let complete = diagnostics
                .iter()
                .map(|diag| diag.to_complete(db))
                .collect::<Vec<_>>();
            diagnostic_error(
                db,
                &complete,
                GenerationError {
                    cause: "cannot resolve the derive provider type".into(),
                    ..fallback
                },
            )
            .with_operation(AuthoredOperation::derive_provider(db, request))
        }
        NativeDeriveProviderError::WrittenHeader {
            message,
            request,
            diagnostics,
        } => {
            let complete = diagnostics
                .iter()
                .map(|diag| diag.to_complete(db))
                .collect::<Vec<_>>();
            diagnostic_error(
                db,
                &complete,
                GenerationError {
                    cause: message.into(),
                    ..fallback
                },
            )
            .with_operation(AuthoredOperation::impl_header(db, request))
        }
        NativeDeriveProviderError::RequiresOverride {
            requires_fn,
            impl_trait,
        } => {
            let diag = hir::core::meta::derive_requires_diagnostic(requires_fn, impl_trait)
                .to_complete(db);
            let owner = BodyOwner::func(db, requires_fn);
            let summary = GenerationError {
                cause: "computed derive requirements (`requires`) are not accepted yet; write required bounds in the derive header `where` clause".into(),
                ..fallback
            };
            let mut error = diagnostic_error(db, std::slice::from_ref(&diag), summary.clone())
                .with_operation(
                    owner
                        .authored_identity(db)
                        .map(AuthoredOperation::DeriveRequires),
                );
            let body = body_diagnostics(db, requires_fn);
            if body.iter().any(|diag| diag.severity == Severity::Error) {
                error.details.independent.push(
                    diagnostic_error(
                        db,
                        &body,
                        GenerationError {
                            cause: "authored provider body diagnostics".into(),
                            ..summary
                        },
                    )
                    .with_checked_body(db, owner),
                );
            }
            error
        }
        NativeDeriveProviderError::Provider(failure) => {
            let complete = failure
                .vouchers()
                .iter()
                .map(|voucher| voucher.to_complete(db))
                .collect::<Vec<_>>();
            diagnostic_error(
                db,
                &complete,
                GenerationError {
                    cause: format!(
                        "provider application not admitted: {}",
                        failure.description()
                    ),
                    ..fallback
                },
            )
        }
        NativeDeriveProviderError::Target(failure) => {
            let complete = failure
                .vouchers()
                .iter()
                .map(|voucher| voucher.to_complete(db))
                .collect::<Vec<_>>();
            diagnostic_error(
                db,
                &complete,
                GenerationError {
                    cause: format!("{target_label}: {}", failure.description()),
                    ..fallback
                },
            )
        }
    }
}

struct ProviderEvalRequest<'db> {
    file: File,
    header: ItemKind<'db>,
    provider_key: hir::analysis::semantic::SemanticInstanceKey<'db>,
    derive_input: Option<(TypeHandle<'db>, hir::hir_def::scope_graph::ScopeId<'db>)>,
    site: RequestSite,
}

fn provider_evidence_error<'db>(
    db: &'db DriverDataBase,
    header: ItemKind<'db>,
    evidence: PackageEvidence<'db>,
    requesting_roots: &[url::Url],
    url: &url::Url,
    site: RequestSite,
) -> Option<GenerationError> {
    if evidence.is_empty() {
        return None;
    }
    let roots = requesting_roots
        .iter()
        .map(|root| {
            db.workspace()
                .containing_ingot(db, root.clone())
                .expect("a requesting package is in the database")
        })
        .collect::<Vec<_>>();
    let trust = EvaluationTrust::for_roots(db, header.top_mod(db), &roots);
    let requesting = SemanticDiagnosticSpan::Item(header);
    let request_kind = if matches!(site, RequestSite::Module(_)) {
        "module"
    } else {
        "derive"
    };
    let denials = trust.judge_evidence(db, evidence, requesting, &mut Default::default());
    GenerationError::combine(denials.into_iter().map(|denial| {
        let mut diagnostic = denial.to_complete(db);
        let application = denial
            .root
            .config(db)
            .as_ref()
            .and_then(|config| config.metadata.name.clone())
            .map_or_else(|| denial.root.base(db).to_string(), |name| name.to_string());
        diagnostic.message = format!(
            "{} ({request_kind} requested by application `{application}`)",
            diagnostic.message
        );
        let mut failure = GenerationError::simple(
            url.clone(),
            site.display_range(),
            db.format_ordered_diagnostics(std::slice::from_ref(&diagnostic)),
        );
        failure.details.authored = Some(diagnostic);
        failure.for_request(url.clone(), site)
    }))
}

fn evaluate_provider_instance<'db>(
    db: &'db DriverDataBase,
    request: ProviderEvalRequest<'db>,
    requesting_roots: &[url::Url],
) -> Result<FrozenCode, GenerationError> {
    let ProviderEvalRequest {
        file,
        header,
        provider_key,
        derive_input,
        site,
    } = request;
    let range = site.display_range();
    let url = file.url(db).expect("indexed generation input");
    let error = |range, cause| GenerationError::simple(url.clone(), range, cause);
    let BodyOwner::Func(provider, _) = provider_key.owner(db) else {
        return Err(error(range, "provider is not a function instance".into()));
    };
    if !provider.is_const(db) || provider.body(db).is_none() || provider.declares_generic_params(db)
    {
        return Err(error(
            range,
            "provider must be an authored nongeneric const function".into(),
        ));
    }
    let code = resolve_lib_type_path(db, provider.scope(), "core::meta::Code")
        .ok_or_else(|| error(range, "missing core::meta::Code carrier".into()))?;
    let item = resolve_lib_type_path(db, provider.scope(), "core::meta::Item")
        .ok_or_else(|| error(range, "missing core::meta::Item kind".into()))?;
    let arguments = provider.arg_tys(db);
    let (arguments_match, signature) = if derive_input.is_some() {
        let carrier = resolve_lib_type_path(db, provider.scope(), "core::meta::Type")
            .ok_or_else(|| error(range, "missing core::meta::Type carrier".into()))?;
        let argument = arguments.first().map(|arg| arg.instantiate_identity());
        (
            arguments.len() == 1
                && argument.is_some_and(|arg| arg.as_view(db).unwrap_or(arg) == carrier),
            "const fn(Type) -> Code<Item>",
        )
    } else {
        (arguments.is_empty(), "const fn() -> Code<Item>")
    };
    if !arguments_match
        || provider
            .return_ty(db)
            .as_view(db)
            .unwrap_or(provider.return_ty(db))
            != TyId::app(db, code, item)
    {
        return Err(error(
            range,
            format!(
                "provider signature must be {signature}: args={:?}, result={}, expected={}",
                arguments
                    .iter()
                    .map(|a| a.instantiate_identity().pretty_print(db))
                    .collect::<Vec<_>>(),
                provider.return_ty(db).pretty_print(db),
                TyId::app(db, code, item).pretty_print(db)
            ),
        ));
    }

    let diagnostics = &check_func_body(db, provider).0;
    if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity() == Severity::Error)
    {
        let complete = diagnostics
            .iter()
            .map(|diagnostic| diagnostic.to_complete(db))
            .collect::<Vec<_>>();
        return Err(diagnostic_error(
            db,
            &complete,
            error(range, "authored provider body diagnostics".into()),
        )
        .with_checked_body(db, BodyOwner::Func(provider, None)));
    }

    if let Some((callee, errors)) = first_ill_typed_body(db, provider_key) {
        let name = match callee {
            BodyOwner::Func(function, _) => function
                .name(db)
                .to_opt()
                .map(|name| format!("`{}`", name.data(db))),
            _ => None,
        };
        return Err(diagnostic_error(
            db,
            &errors,
            error(
                range,
                format!(
                    "the provider evaluates {}, whose authored body has errors",
                    name.unwrap_or_else(|| "a constant".to_string())
                ),
            ),
        )
        .with_checked_body(db, callee));
    }

    let owner = provider_key.owner(db);
    let instance = hir::analysis::semantic::SemanticInstance::new(db, provider_key);
    let mut helper_diagnostics = Vec::new();
    let mut validation_diagnostics = Vec::new();
    let mut unresolved = Vec::new();
    {
        use hir::analysis::semantic::access::SemanticAccessCheckResult;
        let mut pending = std::collections::VecDeque::from([instance]);
        let mut seen = std::collections::HashSet::new();
        while let Some(current) = pending.pop_front() {
            if !seen.insert(current) {
                continue;
            }
            match hir::analysis::semantic::access::semantic_access_check_query(db, current) {
                SemanticAccessCheckResult::Ok { .. } => {
                    for callee in current.callees(db) {
                        pending.push_back(hir::analysis::semantic::SemanticInstance::new(
                            db, callee.key,
                        ));
                    }
                }
                SemanticAccessCheckResult::Err(diagnostic) => {
                    let diagnostic = diagnostic.diag(db);
                    let origin_owner = diagnostic.instance.key(db).owner(db);
                    let errors = match origin_owner {
                        BodyOwner::Func(function, _) => body_errors(db, function),
                        _ => Vec::new(),
                    };
                    if !errors.is_empty() {
                        helper_diagnostics.extend(errors);
                    } else {
                        validation_diagnostics.push(diagnostic.to_complete(db));
                    }
                }
                SemanticAccessCheckResult::Blocked(_) => {
                    let origin_owner = current.key(db).owner(db);
                    let errors = match origin_owner {
                        BodyOwner::Func(function, _) => body_errors(db, function),
                        _ => Vec::new(),
                    };
                    if !errors.is_empty() {
                        helper_diagnostics.extend(errors);
                    } else {
                        unresolved.push(BLOCKED_PROVIDER.to_string());
                    }
                }
            }
        }
    }

    if !helper_diagnostics.is_empty() {
        return Err(diagnostic_error(
            db,
            &helper_diagnostics,
            error(range, "authored const helper diagnostics".into()),
        ));
    }
    if !validation_diagnostics.is_empty() {
        return Err(diagnostic_error(
            db,
            &validation_diagnostics,
            error(
                range,
                "authored provider ownership/capability validation failed".into(),
            ),
        ));
    }
    if !unresolved.is_empty() {
        return Err(error(
            range,
            format!(
                "authored provider validation unresolved: {}",
                unresolved.join("; ")
            ),
        ));
    }

    let args = if let Some((input, _)) = derive_input {
        vec![
            hir::core::meta::type_handle_argument(db, input)
                .ok_or_else(|| error(range, "missing core::meta::Type carrier".into()))?,
        ]
    } else {
        Vec::new()
    };
    #[cfg(test)]
    if derive_input.is_none() {
        MODULE_EVALUATION_COUNT.set(MODULE_EVALUATION_COUNT.get() + 1);
    }
    let evaluated = hir::analysis::semantic::eval_const_instance_with_args(db, provider_key, args);
    let value = match evaluated.outcome {
        EvalOutcome::Ready(value) => value,
        EvalOutcome::Failed(cause) => {
            let fallback = error(range, "provider evaluation could not complete".into());
            let failure = match &cause {
                EvalFailure::Ctfe(cause) => evaluation_error(db, owner, cause, fallback, site),
                EvalFailure::Invariant { origin, .. } => {
                    if let Some(span) = span_for_origin_from_body(db, owner.body(db), *origin) {
                        GenerationError::simple(
                            span.file.url(db).unwrap_or(fallback.file),
                            span.range,
                            fallback.cause,
                        )
                    } else {
                        fallback
                    }
                }
            };
            return Err(failure.for_request(url, site));
        }
        EvalOutcome::Blocked(_) => {
            return Err(error(
                range,
                format!("provider evaluation is blocked: {BLOCKED_PROVIDER}"),
            ));
        }
    };

    if let Some(failure) =
        provider_evidence_error(db, header, evaluated.evidence, requesting_roots, &url, site)
    {
        return Err(failure);
    }

    let SemConstValue::ItemCode { code, .. } = value.value(db) else {
        return Err(error(
            range,
            "provider returned an ordinary value rather than checked item code".into(),
        ));
    };
    // Freezing computes the constant arguments of the types the code names and
    // hands their values on, so those evaluations are evidence of the request
    // and are judged at its header like the provider's own.
    let (frozen, freeze_evidence) = code
        .freeze_for_request(db, header.scope(), derive_input.map(|(_, scope)| scope))
        .map_err(|cause| error(range, cause.into()))?;
    if let Some(failure) =
        provider_evidence_error(db, header, freeze_evidence, requesting_roots, &url, site)
    {
        return Err(failure);
    }
    Ok(frozen)
}

#[cfg(test)]
mod tests {
    use super::{MODULE_EVALUATION_COUNT, PREPARATION_PARSE_COUNT, prepare_file, prepare_ingots};
    use crate::DriverDataBase;
    use common::{
        InputDb,
        ingot::Stage,
        stdlib::{HasBuiltinCore, HasBuiltinStd},
    };
    use url::Url;

    #[test]
    fn module_provider_runs_once_across_staged_views() {
        let opening = include_str!("../tests/fixtures/generated_modules_opening.fe");
        let mut db = DriverDataBase::default();
        db.initialize_builtin_core();
        db.initialize_builtin_std();
        let file = db.workspace().update(
            &mut db,
            Url::parse("file:///module-evaluation-count/opening.fe").unwrap(),
            opening.into(),
        );
        MODULE_EVALUATION_COUNT.set(0);
        assert!(prepare_file(&mut db, file).unwrap());
        for stage in [
            Stage::InterfaceInput,
            Stage::ClosedInterface,
            Stage::Prepared,
        ] {
            let _ = db.top_mod_in(file, stage).scope_graph(&db);
        }
        assert_eq!(MODULE_EVALUATION_COUNT.get(), 1);
    }

    #[test]
    fn unchanged_dependency_is_not_reparsed_to_discover_derive_requests() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for (name, dependencies, source) in [
            (
                "leaf",
                "",
                "// use this with an application\npub fn leaf() {}\n",
            ),
            (
                "app",
                "leaf = { path = \"../leaf\" }",
                "pub fn answer() {}\n",
            ),
        ] {
            let package = root.join(name);
            std::fs::create_dir_all(package.join("src")).unwrap();
            std::fs::write(
                package.join("fe.toml"),
                format!("[ingot]\nname = \"{name}\"\nversion = \"0.1.0\"\n[dependencies]\n{dependencies}\n"),
            )
            .unwrap();
            std::fs::write(package.join("src/lib.fe"), source).unwrap();
        }
        let root = Url::from_directory_path(root).unwrap();
        let app = root.join("app/").unwrap();
        let mut db = DriverDataBase::default();
        assert!(!crate::init_ingot(&mut db, &app));

        PREPARATION_PARSE_COUNT.set(0);
        assert!(!prepare_ingots(&mut db, std::slice::from_ref(&app)).unwrap());
        assert_eq!(PREPARATION_PARSE_COUNT.get(), 1);

        let application_source = root.join("app/src/lib.fe").unwrap();
        db.workspace()
            .update(&mut db, application_source, "pub fn edited() {}\n".into());
        assert!(!prepare_ingots(&mut db, std::slice::from_ref(&app)).unwrap());
        assert_eq!(
            PREPARATION_PARSE_COUNT.get(),
            1,
            "the unchanged dependency was parsed again",
        );

        let dependency_source = root.join("leaf/src/lib.fe").unwrap();
        let ordinary = "// still usable with an application\npub fn updated() {}\n";
        db.workspace()
            .update(&mut db, dependency_source.clone(), ordinary.into());
        assert!(!prepare_ingots(&mut db, std::slice::from_ref(&app)).unwrap());
        assert_eq!(PREPARATION_PARSE_COUNT.get(), 2);

        let derive = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}
trait Value { fn get() -> u256 }
struct Provider {}
impl Derive<trait Value> for Provider {
    const fn derive(_ ty: Type) -> Code<Item> {
        quote { fn get() -> u256 { 7 } }
    }
}
struct Subject {}
impl Value for Subject with (Provider)
"#;
        db.workspace()
            .update(&mut db, dependency_source.clone(), derive.into());
        assert!(prepare_ingots(&mut db, std::slice::from_ref(&app)).unwrap());
        assert_eq!(PREPARATION_PARSE_COUNT.get(), 3);
        assert!(db.generation_inputs().requests(&db).iter().any(|request| {
            request.target_file == dependency_source
                && request
                    .derive_members()
                    .is_some_and(|members| members.body.is_some())
        }));

        db.workspace()
            .update(&mut db, dependency_source, ordinary.into());
        assert!(!prepare_ingots(&mut db, std::slice::from_ref(&app)).unwrap());
        assert_eq!(PREPARATION_PARSE_COUNT.get(), 4);
        assert!(db.generation_inputs().requests(&db).is_empty());
    }
}
