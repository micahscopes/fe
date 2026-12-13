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
//!    and exact provider selected in Stage 1, keyed 1-to-1 by `(Url, TextRange)`
//!    request identity), then publish complete interface and body plans into
//!    `Stage::Prepared` so the returned definitions consume the fixed interfaces
//!    and undergo ordinary conformance checking once. On any error, the unit's
//!    generated plans are cleared so no partial output is published.

use crate::DriverDataBase;
use common::{
    InputDb,
    diagnostics::{
        CompleteDiagnostic, DiagnosticPass, GlobalErrorCode, Severity, Span, SubDiagnostic,
    },
    file::File,
    generation::{FrozenCode, FrozenGenerationRequest},
    ingot::{IngotKind, Stage},
};
use hir::{
    analysis::{
        diagnostics::DiagnosticVoucher,
        semantic::{CtfeError, EvalFailure, EvalOutcome, SemConstValue, SemOrigin},
        ty::{
            corelib::resolve_lib_type_path,
            ty_check::{BodyOwner, check_func_body},
            ty_def::TyId,
        },
    },
    core::meta::{NativeDeriveProvider, NativeDeriveProviderError, TypeHandle},
    hir_def::HirIngot,
    span::LazySpan,
};
use parser::ast::{self, prelude::*};

#[derive(Clone, Debug)]
pub struct GenerationError {
    pub file: url::Url,
    pub range: parser::TextRange,
    pub cause: String,
    pub related: Vec<(url::Url, parser::TextRange, String)>,
}

impl std::fmt::Display for GenerationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}..{}: {}",
            self.file,
            u32::from(self.range.start()),
            u32::from(self.range.end()),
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
            range,
            cause,
            related: Vec::new(),
        }
    }

    /// Format the error with its `file:line:column` position in `db`.
    pub fn located(&self, db: &DriverDataBase) -> String {
        format!(
            "{}: {}",
            format_location(db, &self.file, self.range),
            self.cause
        )
    }
}

const PROVIDER_VIEW_RULE: &str = "a provider runs against authored text and sealed dependencies; what generation produces in its own package is not available to it. Defer calls or body reads to the generated body or share an ordinary helper function instead";

const PROVIDER_VIEW_BRIEF: &str = "a provider cannot read ungenerated members of its own package";

const BLOCKED_PROVIDER: &str = "it depends on a value that is not known where the header is written, such as a const parameter of a generic header";

fn with_view_note(mut error: GenerationError) -> GenerationError {
    error.cause = format!("{}\nnote: {PROVIDER_VIEW_RULE}", error.cause);
    error
}

fn quoted_names(
    db: &DriverDataBase,
    ingot: common::ingot::Ingot<'_>,
) -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    for (_, file) in ingot.files(db).iter() {
        if !matches!(file.kind(db), Some(common::file::IngotFileKind::Source)) {
            continue;
        }
        let (green, _) = parser::parse_source_file(file.text(db), parser::RecoveryMode::Recover);
        let root = ast::Root::cast(parser::SyntaxNode::new_root(green)).unwrap();
        for quote in root.syntax().descendants().filter_map(ast::QuoteExpr::cast) {
            for node in quote.syntax().descendants() {
                if let Some(function) = ast::Func::cast(node.clone()) {
                    names.extend(function.sig().name().map(|name| name.text().to_string()));
                } else if let Some(constant) = ast::Const::cast(node.clone()) {
                    names.extend(constant.name().map(|name| name.text().to_string()));
                } else if let Some(implementation) = ast::ImplTrait::cast(node) {
                    for token in implementation
                        .trait_ref()
                        .iter()
                        .flat_map(|trait_ref| trait_ref.syntax().descendants_with_tokens())
                        .filter_map(|element| element.into_token())
                        .filter(|token| token.kind() == parser::SyntaxKind::Ident)
                    {
                        names.insert(token.text().to_string());
                    }
                }
            }
        }
    }
    names
}

fn about_generated(
    db: &DriverDataBase,
    diagnostic: &hir::analysis::ty::diagnostics::FuncBodyDiag<'_>,
    quoted: &std::collections::HashSet<String>,
) -> bool {
    use hir::analysis::{
        name_resolution::diagnostics::PathResDiag,
        ty::diagnostics::{BodyDiag, FuncBodyDiag, TraitConstraintDiag, TyDiagCollection},
    };
    let written = |name: &hir::hir_def::IdentId<'_>| quoted.contains(name.data(db).as_str());
    let path_diag = |diagnostic: &PathResDiag<'_>| match diagnostic {
        PathResDiag::NotFound(_, name) => written(name),
        PathResDiag::MethodNotFound { method_name, .. } => written(method_name),
        _ => false,
    };
    match diagnostic {
        FuncBodyDiag::Body(BodyDiag::UndefinedVariable(_, name, _)) => written(name),
        FuncBodyDiag::NameRes(diagnostic)
        | FuncBodyDiag::Ty(TyDiagCollection::PathRes(diagnostic)) => path_diag(diagnostic),
        FuncBodyDiag::Ty(TyDiagCollection::Satisfiability(
            TraitConstraintDiag::TraitBoundNotSat { primary_goal, .. },
        )) => primary_goal
            .def(db)
            .name(db)
            .to_opt()
            .is_some_and(|name| written(&name)),
        FuncBodyDiag::Ty(TyDiagCollection::Satisfiability(
            TraitConstraintDiag::PendingProviderEquation { .. },
        )) => true,
        _ => false,
    }
}

fn body_about_generated(db: &DriverDataBase, function: hir::hir_def::Func<'_>) -> bool {
    let quoted = quoted_names(db, function.scope().ingot(db));
    check_func_body(db, function)
        .0
        .iter()
        .filter(|diagnostic| diagnostic.severity() == Severity::Error)
        .any(|diagnostic| about_generated(db, diagnostic, &quoted))
}

fn view_brief(generated: bool) -> String {
    if generated {
        format!(" ({PROVIDER_VIEW_BRIEF})")
    } else {
        String::new()
    }
}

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
        fallback.range = span.range;
    }
    for diag in diagnostics {
        for sub in &diag.sub_diagnostics {
            if let Some(span) = &sub.span
                && let Some(url) = span.file.url(db)
                && (url != fallback.file || span.range != fallback.range)
                && !sub.message.is_empty()
            {
                fallback
                    .related
                    .push((url, span.range, sub.message.clone()));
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
    fallback.cause = format!(
        "{}: {}\n{}",
        fallback.cause,
        details,
        db.format_complete_diagnostics(diagnostics)
    );
    fallback
}

fn body_errors(db: &DriverDataBase, function: hir::hir_def::Func<'_>) -> Vec<CompleteDiagnostic> {
    check_func_body(db, function)
        .0
        .iter()
        .map(|diagnostic| diagnostic.to_complete(db))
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

fn evaluation_error<'db>(
    db: &'db DriverDataBase,
    mut owner: BodyOwner<'db>,
    error: &CtfeError<'db>,
    fallback: GenerationError,
) -> GenerationError {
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
        let complete = body_errors(db, function);
        if !complete.is_empty() {
            let generated = body_about_generated(db, function);
            let error = diagnostic_error(
                db,
                &complete,
                GenerationError {
                    cause: format!("authored const helper diagnostics{}", view_brief(generated)),
                    ..fallback
                },
            );
            return if generated {
                with_view_note(error)
            } else {
                error
            };
        }
    }

    let resolve_origin_span = |owner: BodyOwner<'db>, origin: SemOrigin<'db>| {
        let (owner, origin) = match library_call {
            Some(call) if in_embedded_library(db, owner) => call,
            _ => (owner, origin),
        };
        owner.body(db).and_then(|body| match origin {
            SemOrigin::Expr(expr) => expr.span(body).resolve(db),
            _ => None,
        })
    };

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

    let (origin, cause) = match error {
        CtfeError::DivisionByZero { origin } => {
            (*origin, "division by zero in const context".to_string())
        }
        CtfeError::ArithmeticOverflow { origin } => {
            (*origin, "arithmetic overflow in const context".to_string())
        }
        CtfeError::InvalidOperation { origin, message } => (*origin, message.clone()),
        CtfeError::OutOfBounds { origin } => {
            (*origin, "constant index outside record or aggregate".into())
        }
        CtfeError::NonConstCall { origin } => (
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
        CtfeError::StepLimitExceeded { origin } => {
            (*origin, "existing CTFE step limit exceeded".into())
        }
        CtfeError::RecursionLimitExceeded { origin } => {
            (*origin, "existing CTFE recursion limit exceeded".into())
        }
        _ => return fallback,
    };

    match resolve_origin_span(owner, origin) {
        Some(span) => GenerationError::simple(
            span.file.url(db).unwrap_or(fallback.file),
            span.range,
            cause,
        ),
        None => GenerationError { cause, ..fallback },
    }
}

struct FileRequests {
    url: url::Url,
    explicit_requests: Vec<(ast::ImplTrait, parser::TextRange, parser::TextRange)>,
}

impl FileRequests {
    fn is_empty(&self) -> bool {
        self.explicit_requests.is_empty()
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
    let text = file.text(db).clone();
    let Some(root) = scan_syntax(&text) else {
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
    let result = prepare_unit(db, &files, &syntaxes);
    if result.is_err() {
        db.generation_inputs().clear_files(db, &files);
    }
    result
}

struct IngotPlan {
    files: Vec<url::Url>,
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
        for (_, dependency) in ingot.resolved_external_ingots(db).iter() {
            visit(db, *dependency, index, in_progress, plans);
        }
        let files = ingot
            .files(db)
            .iter()
            .filter(|(_, file)| matches!(file.kind(db), Some(common::file::IngotFileKind::Source)))
            .map(|(url, _)| url.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        plans.push(IngotPlan { files });
        let done = plans.len() - 1;
        index.insert(base, done);
        Some(done)
    }

    let mut index = std::collections::HashMap::new();
    let mut in_progress = std::collections::HashSet::new();
    let mut plans = Vec::new();
    for root in roots {
        if let Some(ingot) = db.workspace().containing_ingot(db, root.clone()) {
            visit(db, ingot, &mut index, &mut in_progress, &mut plans);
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
    if roots.is_empty() {
        return Ok(false);
    }
    let plans = plan_ingots(db, roots);
    let mut any_prepared = false;
    for (idx, plan) in plans.iter().enumerate() {
        db.generation_inputs().clear_files(db, &plan.files);
        let mut syntaxes = Vec::new();
        for url in &plan.files {
            let file = db
                .workspace()
                .get(db, url)
                .expect("a planned ingot file is in the database");
            if let Some(root) = scan_syntax(file.text(db)) {
                syntaxes.push((url.clone(), root));
            }
        }
        if syntaxes.is_empty() {
            continue;
        }
        match prepare_unit(db, &plan.files, &syntaxes) {
            Ok(prepared) => {
                any_prepared |= prepared;
            }
            Err(error) => {
                for failed in &plans[idx..] {
                    db.generation_inputs().clear_files(db, &failed.files);
                }
                return Err(error);
            }
        }
    }
    Ok(any_prepared)
}

/// Prepare every authored derive request of `roots` and their dependencies in
/// place, discarding the boolean change flag.
pub fn prepare_ingots_in_place(
    db: &mut DriverDataBase,
    roots: &[url::Url],
) -> Result<(), GenerationError> {
    prepare_ingots(db, roots).map(|_| ())
}

fn scan_syntax(text: &str) -> Option<ast::Root> {
    if !text.contains("with") {
        return None;
    }
    let (green, parse_errors) = parser::parse_source_file(text, parser::RecoveryMode::Recover);
    let root = ast::Root::cast(parser::SyntaxNode::new_root(green)).unwrap();
    let outside_quotation = |node: &parser::SyntaxNode| {
        !node
            .ancestors()
            .any(|node| ast::QuoteExpr::cast(node).is_some())
    };
    let has_requests = root
        .syntax()
        .descendants()
        .filter_map(ast::ImplTrait::cast)
        .any(|request| request.derive_provider().is_some() && outside_quotation(request.syntax()));
    if !has_requests || !parse_errors.is_empty() {
        return None;
    }
    Some(root)
}

fn analyze_type_definitions_first<'db>(
    db: &'db DriverDataBase,
    module: hir::hir_def::TopLevelMod<'db>,
) {
    let _ = hir::semantic::ingot_growing_cycles(db, module.ingot(db));
}

fn file_requests(
    db: &DriverDataBase,
    file: File,
    stage: Stage,
    root: &ast::Root,
) -> Result<FileRequests, GenerationError> {
    let url = file.url(db).expect("indexed generation input");
    let error = |range, cause| GenerationError::simple(url.clone(), range, cause);
    let module = db.top_mod_in(file, stage);
    analyze_type_definitions_first(db, module);
    let mut explicit_requests = Vec::new();
    for request_ast in root.syntax().descendants().filter_map(ast::ImplTrait::cast) {
        let Some(path) = request_ast.derive_provider() else {
            continue;
        };
        let range = request_ast.syntax().text_range();
        if request_ast
            .syntax()
            .ancestors()
            .any(|node| ast::QuoteExpr::cast(node).is_some())
        {
            continue;
        }
        if !hir::core::lower::syntax_item_cfg_holds(db, module, request_ast.syntax()) {
            continue;
        }
        if request_ast
            .syntax()
            .ancestors()
            .any(|node| ast::BlockExpr::cast(node).is_some())
        {
            return Err(error(
                range,
                "a derive header inside a function body is not supported; declare the header in a module".into(),
            ));
        }
        let request = hir::core::meta::authored_derive_request(db, module, &request_ast)
            .ok_or_else(|| {
                error(
                    range,
                    "cannot recover authored derive header identity".into(),
                )
            })?;
        header_provider_ty(
            db,
            request.scope(),
            request.derive_provider(db),
            path.syntax().text_range(),
            &error,
        )?;
        explicit_requests.push((request_ast, range, path.syntax().text_range()));
    }
    Ok(FileRequests {
        url,
        explicit_requests,
    })
}

fn header_provider_ty<'db>(
    db: &'db DriverDataBase,
    scope: hir::hir_def::scope_graph::ScopeId<'db>,
    provider_path: Option<hir::hir_def::PathId<'db>>,
    path_range: parser::TextRange,
    error: &impl Fn(parser::TextRange, String) -> GenerationError,
) -> Result<TyId<'db>, GenerationError> {
    let provider_path =
        provider_path.ok_or_else(|| error(path_range, "invalid derive provider path".into()))?;
    let resolved = hir::analysis::name_resolution::resolve_path(
        db,
        provider_path,
        scope,
        hir::analysis::ty::trait_resolution::PredicateListId::empty_list(db),
        true,
    )
    .map_err(|_| error(path_range, "cannot resolve the derive provider type".into()))?;
    if let hir::analysis::name_resolution::PathRes::TyAlias(alias, ..) = &resolved
        && !hir::analysis::name_resolution::is_scope_visible_from(db, alias.alias.scope(), scope)
    {
        return Err(error(
            path_range,
            "the derive provider alias is not visible".into(),
        ));
    }
    let (hir::analysis::name_resolution::PathRes::Ty(provider_ty)
    | hir::analysis::name_resolution::PathRes::TyAlias(_, provider_ty, _)) = resolved
    else {
        return Err(error(
            path_range,
            "the derive provider must name a type implementing Derive<P>".into(),
        ));
    };
    if let Some(provider_scope) = provider_ty.as_scope(db)
        && !hir::analysis::name_resolution::is_scope_visible_from(db, provider_scope, scope)
    {
        return Err(error(
            path_range,
            "the derive provider type is not visible".into(),
        ));
    }
    Ok(provider_ty)
}

fn check_stage_lowering(
    db: &DriverDataBase,
    url: &url::Url,
    stage: Stage,
) -> Result<(), GenerationError> {
    let file = db
        .workspace()
        .get(db, url)
        .expect("database keeps every authored file");
    let module = db.top_mod_in(file, stage);
    let _ = module.scope_graph(db);
    let errors = hir::lower::generation_lowering_errors(db, module);
    if let Some(first) = errors.first() {
        return Err(GenerationError::simple(
            first.file.url(db).unwrap_or_else(|| url.clone()),
            first.primary_range,
            first.message.clone(),
        ));
    }
    analyze_type_definitions_first(db, module);
    Ok(())
}

struct AdmittedRequest<'db> {
    url: url::Url,
    file: File,
    range: parser::TextRange,
    provider: NativeDeriveProvider<'db>,
}

fn admit_authored_requests<'db>(
    db: &'db DriverDataBase,
    stage: Stage,
    authored: &[FileRequests],
) -> Result<Vec<AdmittedRequest<'db>>, GenerationError> {
    let mut admitted = Vec::new();
    for found in authored {
        let error = |range, cause| GenerationError::simple(found.url.clone(), range, cause);
        let authored_file = db
            .workspace()
            .get(db, &found.url)
            .expect("database keeps every authored file");
        let authored_module = db.top_mod_in(authored_file, stage);
        for (request_ast, range, path_range) in &found.explicit_requests {
            let request =
                hir::core::meta::authored_derive_request(db, authored_module, request_ast)
                    .ok_or_else(|| {
                        error(
                            *range,
                            "cannot recover authored derive header identity".into(),
                        )
                    })?;
            let provider_ty = header_provider_ty(
                db,
                request.scope(),
                request.derive_provider(db),
                *path_range,
                &error,
            )?;
            let provider = hir::core::meta::native_derive_provider(db, request, provider_ty)
                .map_err(|cause| {
                    provider_error(
                        db,
                        cause,
                        "derive target admission failed",
                        error(*range, String::new()),
                    )
                })?;
            admitted.push(AdmittedRequest {
                url: found.url.clone(),
                file: authored_file,
                range: *range,
                provider,
            });
        }
    }
    Ok(admitted)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct RequestKey {
    url: url::Url,
    range: parser::TextRange,
}

impl Ord for RequestKey {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (&self.url, self.range.start(), self.range.end()).cmp(&(
            &other.url,
            other.range.start(),
            other.range.end(),
        ))
    }
}

impl PartialOrd for RequestKey {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SelectedProviderRecord {
    interface_owner: Option<(url::Url, parser::TextRange)>,
    derive_owner: Option<(url::Url, parser::TextRange)>,
}

fn provider_owner_location<'db>(
    db: &'db DriverDataBase,
    key: hir::analysis::semantic::SemanticInstanceKey<'db>,
) -> Option<(url::Url, parser::TextRange)> {
    let BodyOwner::Func(func, _) = key.owner(db) else {
        return None;
    };
    let span = func.span().resolve(db)?;
    Some((span.file.url(db)?, span.range))
}

fn selected_provider_record<'db>(
    db: &'db DriverDataBase,
    provider: &NativeDeriveProvider<'db>,
) -> SelectedProviderRecord {
    SelectedProviderRecord {
        interface_owner: provider_owner_location(db, provider.interface_provider),
        derive_owner: provider_owner_location(db, provider.derive_provider),
    }
}

fn check_closed_interface_coherence(
    db: &DriverDataBase,
    unit_files: &[url::Url],
) -> Result<(), GenerationError> {
    use hir::analysis::ty::diagnostics::{TraitLowerDiag, TyDiagCollection};

    for url in unit_files {
        check_stage_lowering(db, url, Stage::ClosedInterface)?;
    }

    let mut errors = Vec::new();
    for url in unit_files {
        let file = db
            .workspace()
            .get(db, url)
            .expect("database keeps every authored file");
        let module = db.top_mod_in(file, Stage::ClosedInterface);
        for &impl_trait in module.all_impl_traits(db) {
            let (_, diags) = impl_trait.header_and_interface_diags(db);
            let is_derive_header = impl_trait.derive_provider(db).is_some();
            for diag in diags {
                let is_coherence_error = matches!(
                    &diag,
                    TyDiagCollection::TraitLower(
                        TraitLowerDiag::ConflictTraitImpl { .. }
                            | TraitLowerDiag::ExternalTraitForExternalType(_)
                            | TraitLowerDiag::UnsafeLocalBoundBlanketImpl(_)
                            | TraitLowerDiag::CyclicTraitRef(_)
                            | TraitLowerDiag::CyclicSuperTraits(_)
                    )
                );
                if is_derive_header || is_coherence_error {
                    let complete = diag.to_complete(db);
                    if complete.severity == Severity::Error {
                        errors.push((url.clone(), complete));
                    }
                }
            }
        }
    }

    if let Some((fallback_url, first)) = errors.first() {
        let fallback_url = fallback_url.clone();
        let fallback_range = first
            .first_span()
            .map_or_else(|| parser::TextRange::empty(0.into()), |span| span.range);
        let all: Vec<CompleteDiagnostic> = errors.into_iter().map(|(_, diag)| diag).collect();
        return Err(diagnostic_error(
            db,
            &all,
            GenerationError::simple(
                fallback_url,
                fallback_range,
                "closed interface check failed before body generation".into(),
            ),
        ));
    }
    Ok(())
}

fn prepare_unit(
    db: &mut DriverDataBase,
    unit_files: &[url::Url],
    syntaxes: &[(url::Url, ast::Root)],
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
        .collect::<Result<Vec<_>, _>>()?;

    if found_requests.iter().all(FileRequests::is_empty) {
        return Ok(false);
    }

    // Stage 1: select providers once and evaluate `Derive::interface` in `Stage::InterfaceInput`.
    let mut stage1_by_key: std::collections::BTreeMap<
        RequestKey,
        (SelectedProviderRecord, FrozenCode),
    > = std::collections::BTreeMap::new();
    {
        let admitted = admit_authored_requests(db, Stage::InterfaceInput, &found_requests)?;
        for request in admitted {
            let key = RequestKey {
                url: request.url,
                range: request.range,
            };
            let selected = selected_provider_record(db, &request.provider);
            let frozen_interface = evaluate_provider_instance(
                db,
                ProviderEvalRequest {
                    file: request.file,
                    stage: Stage::InterfaceInput,
                    provider_key: request.provider.interface_provider,
                    input: request.provider.input,
                    header_scope: request.provider.header_scope,
                    range: request.range,
                },
            )?;
            if stage1_by_key
                .insert(key.clone(), (selected, frozen_interface))
                .is_some()
            {
                return Err(GenerationError::simple(
                    key.url,
                    key.range,
                    "duplicate derive request identity in preparation unit".into(),
                ));
            }
        }
    }

    let stage1_plans: Vec<FrozenGenerationRequest> = stage1_by_key
        .iter()
        .map(|(key, (_, iface))| {
            FrozenGenerationRequest::with_interface(key.url.clone(), key.range, iface.clone())
        })
        .collect();
    db.generation_inputs()
        .replace_files(db, unit_files, &stage1_plans);

    // Check Stage-1 interface lowering and ordinary header/coherence rules in
    // `Stage::ClosedInterface` before evaluating any Stage-2 body provider.
    check_closed_interface_coherence(db, unit_files)?;

    // Stage 2: evaluate `Derive::derive` in `Stage::InterfaceInput` (authored code plus
    // sealed dependencies only, using the exact provider selected in Stage 1 and matched
    // 1-to-1 by `(Url, TextRange)` request identity). Returned definitions consume the
    // fixed interfaces when lowered and checked in `Stage::Prepared`.
    let stage2_plans: Vec<FrozenGenerationRequest> = {
        let admitted = admit_authored_requests(db, Stage::InterfaceInput, &found_requests)?;
        let mut complete_plans = Vec::with_capacity(stage1_by_key.len());
        for request in admitted {
            let key = RequestKey {
                url: request.url,
                range: request.range,
            };
            let Some((expected_provider, frozen_interface)) = stage1_by_key.remove(&key) else {
                return Err(GenerationError::simple(
                    key.url,
                    key.range,
                    "derive request identity changed between interface and body stages".into(),
                ));
            };
            let current_provider = selected_provider_record(db, &request.provider);
            if current_provider != expected_provider {
                return Err(GenerationError::simple(
                    key.url,
                    key.range,
                    "derive provider selection changed between interface and body stages".into(),
                ));
            }
            let frozen_body = evaluate_provider_instance(
                db,
                ProviderEvalRequest {
                    file: request.file,
                    stage: Stage::InterfaceInput,
                    provider_key: request.provider.derive_provider,
                    input: request.provider.input,
                    header_scope: request.provider.header_scope,
                    range: request.range,
                },
            )?;
            complete_plans.push(FrozenGenerationRequest::complete(
                key.url,
                key.range,
                frozen_interface,
                frozen_body,
            ));
        }
        if let Some((missing_key, _)) = stage1_by_key.into_iter().next() {
            return Err(GenerationError::simple(
                missing_key.url,
                missing_key.range,
                "derive request disappeared between interface and body stages".into(),
            ));
        }
        complete_plans
    };

    db.generation_inputs()
        .replace_files(db, unit_files, &stage2_plans);

    // Verify Stage-2 lowering in `Stage::Prepared`.
    for url in unit_files {
        check_stage_lowering(db, url, Stage::Prepared)?;
    }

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
        let errors = hir::analysis::ty::ty_check::check_body(db, owner)
            .0
            .iter()
            .map(|diagnostic| diagnostic.to_complete(db))
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect::<Vec<_>>();
        if !errors.is_empty() {
            return Some((owner, errors));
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
        NativeDeriveProviderError::RequiresOverride {
            requires_fn,
            impl_trait,
        } => {
            let diag = hir::analysis::ty::diagnostics::TyDiagCollection::Impl(
                hir::analysis::ty::diagnostics::ImplDiag::DeriveRequiresNotSupported {
                    primary: requires_fn.span().into(),
                    header: impl_trait.span().into(),
                },
            )
            .to_complete(db);
            diagnostic_error(
                db,
                &[diag],
                GenerationError {
                    cause: "computed derive requirements (`requires`) are not accepted yet; write required bounds in the derive header `where` clause".into(),
                    ..fallback
                },
            )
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
    stage: Stage,
    provider_key: hir::analysis::semantic::SemanticInstanceKey<'db>,
    input: TypeHandle<'db>,
    header_scope: hir::hir_def::scope_graph::ScopeId<'db>,
    range: parser::TextRange,
}

fn evaluate_provider_instance<'db>(
    db: &'db DriverDataBase,
    request: ProviderEvalRequest<'db>,
) -> Result<FrozenCode, GenerationError> {
    let ProviderEvalRequest {
        file,
        stage,
        provider_key,
        input,
        header_scope,
        range,
    } = request;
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
    let carrier = resolve_lib_type_path(db, provider.scope(), "core::meta::Type")
        .ok_or_else(|| error(range, "missing core::meta::Type carrier".into()))?;
    let code = resolve_lib_type_path(db, provider.scope(), "core::meta::Code")
        .ok_or_else(|| error(range, "missing core::meta::Code carrier".into()))?;
    let item = resolve_lib_type_path(db, provider.scope(), "core::meta::Item")
        .ok_or_else(|| error(range, "missing core::meta::Item kind".into()))?;
    let arguments = provider.arg_tys(db);
    if arguments.len() != 1
        || arguments[0]
            .instantiate_identity()
            .as_view(db)
            .unwrap_or(arguments[0].instantiate_identity())
            != carrier
        || provider
            .return_ty(db)
            .as_view(db)
            .unwrap_or(provider.return_ty(db))
            != TyId::app(db, code, item)
    {
        return Err(error(
            range,
            format!(
                "provider signature must be const fn(Type) -> Code<Item>: args={:?}, result={}, expected={}",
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
    if !body_errors(db, provider).is_empty() {
        let quoted = quoted_names(db, provider.scope().ingot(db));
        for diagnostic in diagnostics {
            if let hir::analysis::ty::diagnostics::FuncBodyDiag::Body(
                hir::analysis::ty::diagnostics::BodyDiag::UndefinedVariable(span, name, _),
            ) = diagnostic
                && quoted.contains(name.data(db).as_str())
                && let Some(span) = span.resolve(db)
            {
                return Err(GenerationError::simple(
                    span.file.url(db).unwrap_or(url.clone()),
                    span.range,
                    format!(
                        "authored provider references undefined variable `{}`; generated output is not authored input",
                        name.data(db)
                    ),
                ));
            }
        }
        let generated = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity() == Severity::Error)
            .any(|diagnostic| about_generated(db, diagnostic, &quoted));
        let complete = diagnostics
            .iter()
            .map(|diagnostic| diagnostic.to_complete(db))
            .collect::<Vec<_>>();
        let failure = diagnostic_error(
            db,
            &complete,
            error(
                range,
                format!(
                    "authored provider body diagnostics{}",
                    view_brief(generated)
                ),
            ),
        );
        return Err(if generated {
            with_view_note(failure)
        } else {
            failure
        });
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
                    "the provider evaluates {}, whose body does not check without errors in the current preparation stage; {PROVIDER_VIEW_RULE}",
                    name.unwrap_or_else(|| "a constant".to_string())
                ),
            ),
        ));
    }

    let owner = provider_key.owner(db);
    let instance = hir::analysis::semantic::SemanticInstance::new(db, provider_key);
    let mut helper_diagnostics = Vec::new();
    let mut validation_diagnostics = Vec::new();
    let mut unresolved = Vec::new();
    let mut untrusted_use = None;
    let trust =
        hir::analysis::semantic::access::EvaluationTrust::new(db, db.top_mod_in(file, stage));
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
                    if untrusted_use.is_none() {
                        untrusted_use = trust
                            .untrusted_use(db, current)
                            .map(|voucher| voucher.to_complete(db));
                    }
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
    if let Some(diagnostic) = untrusted_use {
        let header = error(
            range,
            "the provider runs unsafe code of a package that is not trusted".into(),
        );
        let (header_file, header_range) = (header.file.clone(), header.range);
        let mut failure = diagnostic_error(db, &[diagnostic], header);
        failure.file = header_file;
        failure.range = header_range;
        return Err(failure);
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

    let arg = hir::core::meta::type_handle_argument(db, input)
        .ok_or_else(|| error(range, "missing core::meta::Type carrier".into()))?;
    let value =
        match hir::analysis::semantic::eval_const_instance_with_args(db, provider_key, vec![arg]) {
            EvalOutcome::Ready(value) => value,
            EvalOutcome::Failed(cause) => {
                let fallback = error(range, format!("provider evaluation failed: {cause:?}"));
                return Err(match &cause {
                    EvalFailure::Ctfe(cause) => evaluation_error(db, owner, cause, fallback),
                    _ => fallback,
                });
            }
            EvalOutcome::Blocked(_) => {
                return Err(error(
                    range,
                    format!("provider evaluation is blocked: {BLOCKED_PROVIDER}"),
                ));
            }
        };

    let SemConstValue::ItemCode { code, .. } = value.value(db) else {
        return Err(error(
            range,
            "provider returned an ordinary value rather than checked item code".into(),
        ));
    };
    code.freeze(db, Some(header_scope))
        .map_err(|cause| error(range, cause.into()))
}
