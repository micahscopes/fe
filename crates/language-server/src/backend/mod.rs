use async_lsp::ClientSocket;
use common::{InputDb, file::IngotFileKind, ingot::IngotKind, stdlib::is_embedded_builtin};
use driver::{DriverDataBase, generation::GenerationError};
use hir::hir_def::HirIngot;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use tokio::sync::broadcast;
use url::Url;

use crate::virtual_files::{VirtualFiles, materialize_builtins};

/// Failure modes for work dispatched via [`Backend::spawn_on_workers`].
///
/// Callers need to distinguish a genuine panic in the analysis pipeline
/// (which is a real bug to report) from a cancelled receiver (which can
/// happen when a request is superseded by a newer one and the awaiting
/// future is dropped before the worker finishes).
#[derive(Debug)]
pub enum WorkerError {
    /// The worker closure panicked. The string is the best-effort extracted
    /// panic payload (via `panic_info.downcast_ref::<&str>()` or `String`),
    /// or `"<non-string panic>"` when the payload isn't a string.
    Panicked(String),
    /// The oneshot was cancelled before the worker finished — normally this
    /// means the caller dropped its future or the worker pool is shutting
    /// down.
    Cancelled,
}

impl std::fmt::Display for WorkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorkerError::Panicked(msg) => write!(f, "worker panicked: {msg}"),
            WorkerError::Cancelled => write!(f, "worker cancelled"),
        }
    }
}

impl std::error::Error for WorkerError {}

pub struct Backend {
    pub(super) client: ClientSocket,
    pub(super) db: DriverDataBase,
    pub(super) workers: tokio::runtime::Runtime,
    pub(super) virtual_files: Option<VirtualFiles>,
    pub(super) readonly_warnings: FxHashSet<Url>,
    pub(super) definition_link_support: bool,
    pub(super) doc_nav_tx: Option<broadcast::Sender<String>>,
    pub(super) doc_reload_tx: Option<broadcast::Sender<String>>,
    pub(super) doc_reload_generation: Arc<AtomicU64>,
    pub(super) docs_url: Option<String>,
    pub(super) lsp_workspace_root: Option<PathBuf>,
    /// The ingots and workspaces whose `fe.toml` sets the database's target.
    pub(super) project_ingots: Vec<Url>,
    /// The target conflict the client was last warned about.
    pub(super) target_conflict: Option<String>,
    /// Latest derive preparation errors, keyed by package base URL or standalone file URL.
    pub(super) generation_errors: FxHashMap<Url, GenerationError>,
    /// Latest diagnostics from each package or standalone file, by publication URL.
    pub(super) diagnostics_by_source:
        BTreeMap<Url, FxHashMap<Url, Vec<async_lsp::lsp_types::Diagnostic>>>,
    pub(super) diagnostic_operations: FxHashSet<hir::analysis::ty::ty_check::AuthoredOperation>,
    pub(super) operation_diagnostic_urls: FxHashSet<Url>,
}

impl Backend {
    pub fn new(
        client: ClientSocket,
        doc_nav_tx: Option<broadcast::Sender<String>>,
        doc_reload_tx: Option<broadcast::Sender<String>>,
        docs_url: Option<String>,
    ) -> Self {
        let db = DriverDataBase::default();
        let mut virtual_files = VirtualFiles::new("fe-language-server-").ok();
        if let Some(vfs) = virtual_files.as_mut()
            && let Err(e) = materialize_builtins(vfs, &db)
        {
            tracing::warn!("failed to materialize builtins: {e}");
            virtual_files = None;
        }

        let workers = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        Self {
            client,
            db,
            workers,
            virtual_files,
            readonly_warnings: FxHashSet::default(),
            definition_link_support: false,
            doc_nav_tx,
            doc_reload_tx,
            doc_reload_generation: Arc::new(AtomicU64::new(0)),
            docs_url,
            lsp_workspace_root: None,
            project_ingots: Vec::new(),
            target_conflict: None,
            generation_errors: FxHashMap::default(),
            diagnostics_by_source: BTreeMap::new(),
            diagnostic_operations: FxHashSet::default(),
            operation_diagnostic_urls: FxHashSet::default(),
        }
    }

    /// Broadcast a doc-navigate event (path like "mylib::Foo/struct").
    pub fn notify_doc_navigate(&self, path: String) {
        if let Some(tx) = &self.doc_nav_tx {
            let _ = tx.send(path);
        }
    }

    /// Broadcast a doc reload with fresh doc_index_json and scip_json.
    pub fn notify_doc_reload(&self, doc_index_json: String, scip_json: Option<String>) {
        if let Some(tx) = &self.doc_reload_tx {
            let payload = serde_json::json!({
                "docIndex": serde_json::from_str::<serde_json::Value>(&doc_index_json)
                    .unwrap_or(serde_json::Value::Null),
                "scipData": scip_json,
            });
            let _ = tx.send(payload.to_string());
        }
    }

    pub fn map_internal_uri_to_client(&self, uri: Url) -> Url {
        if let Some(vfs) = self.virtual_files.as_ref() {
            return vfs.map_internal_to_client(uri);
        }
        uri
    }

    pub fn map_client_uri_to_internal(&self, uri: Url) -> Url {
        if let Some(vfs) = self.virtual_files.as_ref() {
            let mapped = vfs.map_client_to_internal(uri);
            if mapped.scheme() != "file" {
                return mapped;
            }
            return normalize_file_uri(mapped);
        }
        normalize_file_uri(uri)
    }

    pub fn is_virtual_uri(&self, uri: &Url) -> bool {
        self.virtual_files
            .as_ref()
            .is_some_and(|vfs| vfs.is_virtual_uri(uri))
    }

    pub fn virtual_files_mut(&mut self) -> Option<&mut VirtualFiles> {
        self.virtual_files.as_mut()
    }

    pub fn supports_definition_link(&self) -> bool {
        self.definition_link_support
    }

    pub(crate) fn preparation_root_for_ingot(&self, ingot: hir::Ingot<'_>) -> Option<Url> {
        if ingot.kind(&self.db) == IngotKind::StandAlone {
            ingot
                .standalone_file(&self.db)
                .and_then(|file| file.url(&self.db))
        } else if !is_embedded_builtin(ingot.base(&self.db)) {
            Some(ingot.base(&self.db).clone())
        } else {
            None
        }
    }

    pub(crate) fn preparation_root_for_url(&self, url: &Url) -> Option<Url> {
        let ingot = self
            .db
            .workspace()
            .containing_ingot(&self.db, url.clone())?;
        self.preparation_root_for_ingot(ingot)
    }

    pub(crate) fn generation_error_for_ingot(
        &self,
        ingot: hir::Ingot<'_>,
    ) -> Option<&GenerationError> {
        self.preparation_root_for_ingot(ingot)
            .and_then(|root| self.generation_errors.get(&root))
    }

    pub(crate) fn generation_error_for_url(&self, url: &Url) -> Option<&GenerationError> {
        self.preparation_root_for_url(url)
            .and_then(|root| self.generation_errors.get(&root))
    }

    fn all_package_roots(&self) -> Vec<Url> {
        let mut seen = FxHashSet::default();
        let mut roots = Vec::new();
        for url in &self.project_ingots {
            if let Some(ingot) = self.db.workspace().containing_ingot(&self.db, url.clone())
                && ingot.kind(&self.db) != IngotKind::StandAlone
                && !is_embedded_builtin(ingot.base(&self.db))
            {
                let base = ingot.base(&self.db).clone();
                if seen.insert(base.clone()) {
                    roots.push(base);
                }
            }
        }
        for (url, _) in self.db.workspace().all_files(&self.db) {
            if is_embedded_builtin(&url) {
                continue;
            }
            if let Some(ingot) = self.db.workspace().containing_ingot(&self.db, url)
                && ingot.kind(&self.db) != IngotKind::StandAlone
                && !is_embedded_builtin(ingot.base(&self.db))
            {
                let base = ingot.base(&self.db).clone();
                if seen.insert(base.clone()) {
                    roots.push(base);
                }
            }
        }
        roots.sort();
        roots
    }

    fn ingot_depends_on(&self, candidate_root: &Url, target_root: &Url) -> bool {
        if candidate_root == target_root {
            return true;
        }
        let mut visited = FxHashSet::default();
        let mut stack = vec![candidate_root.clone()];
        while let Some(root) = stack.pop() {
            if !visited.insert(root.clone()) {
                continue;
            }
            let Some(ingot) = self.db.workspace().containing_ingot(&self.db, root) else {
                continue;
            };
            for (_, dep) in ingot.resolved_external_ingots(&self.db).iter() {
                let dep_base = dep.base(&self.db).clone();
                if dep_base == *target_root {
                    return true;
                }
                if !is_embedded_builtin(&dep_base) {
                    stack.push(dep_base);
                }
            }
        }
        false
    }

    fn dependent_package_roots(&self, changed_root: &Url) -> Vec<Url> {
        self.all_package_roots()
            .into_iter()
            .filter(|root| self.ingot_depends_on(root, changed_root))
            .collect()
    }

    fn run_guarded_preparation<T, F>(&mut self, clear_urls: &[Url], prepare: F) -> Option<T>
    where
        F: FnOnce(&mut DriverDataBase) -> T,
    {
        match panic::catch_unwind(AssertUnwindSafe(|| {
            #[cfg(test)]
            if crate::lsp_diagnostics::FORCE_PREPARATION_PANIC
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                panic!("__test_induced_preparation_panic__");
            }
            prepare(&mut self.db)
        })) {
            Ok(result) => Some(result),
            Err(panic_info) => {
                if panic_info.is::<salsa::Cancelled>() {
                    panic::resume_unwind(panic_info);
                }
                self.db
                    .generation_inputs()
                    .clear_files(&mut self.db, clear_urls);
                let msg = panic_info
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| panic_info.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("<non-string panic>");
                tracing::error!("generation preparation panicked (skipping): {msg}");
                None
            }
        }
    }

    fn package_source_urls(&self, root: &Url) -> Vec<Url> {
        let Some(ingot) = self.db.workspace().containing_ingot(&self.db, root.clone()) else {
            return Vec::new();
        };
        ingot
            .files(&self.db)
            .iter()
            .filter(|(_, file)| matches!(file.kind(&self.db), Some(IngotFileKind::Source)))
            .map(|(url, _)| url.clone())
            .collect()
    }

    fn prepare_package_roots(&mut self, roots: &[Url]) {
        if roots.is_empty() {
            return;
        }
        let all_files: Vec<Url> = roots
            .iter()
            .flat_map(|root| self.package_source_urls(root))
            .collect();
        let results = self.run_guarded_preparation(&all_files, |db| {
            driver::generation::prepare_ingots_by_package(db, roots)
        });
        for root in roots {
            self.generation_errors.remove(root);
        }
        for (root, result) in results.into_iter().flatten() {
            match result {
                Ok(_) => {
                    self.generation_errors.remove(&root);
                }
                Err(error) => {
                    self.generation_errors.insert(root, error);
                }
            }
        }
    }

    fn prepare_standalone_file(&mut self, url: &Url) {
        let Some(file) = self.db.workspace().get(&self.db, url) else {
            self.db
                .generation_inputs()
                .clear_files(&mut self.db, std::slice::from_ref(url));
            self.generation_errors.remove(url);
            return;
        };
        let result = self.run_guarded_preparation(std::slice::from_ref(url), |db| {
            driver::generation::prepare_file(db, file)
        });
        match result {
            Some(Ok(_)) | None => {
                self.generation_errors.remove(url);
            }
            Some(Err(err)) => {
                self.generation_errors.insert(url.clone(), err);
            }
        }
    }

    pub(crate) fn prepare_workspace(&mut self) {
        self.generation_errors.clear();
        let package_roots = self.all_package_roots();
        self.prepare_package_roots(&package_roots);

        let standalone_urls: Vec<Url> = self
            .db
            .workspace()
            .all_files(&self.db)
            .filter_map(|(url, _)| {
                if is_embedded_builtin(&url) || !url.path().ends_with(".fe") {
                    return None;
                }
                let ingot = self
                    .db
                    .workspace()
                    .containing_ingot(&self.db, url.clone())?;
                (ingot.kind(&self.db) == IngotKind::StandAlone).then_some(url)
            })
            .collect();
        for url in standalone_urls {
            self.prepare_standalone_file(&url);
        }
    }

    /// Re-prepare generation in place after a file change.
    ///
    /// Returns extra URIs in dependent packages that should also have
    /// diagnostics recomputed.
    pub(crate) fn prepare_after_change(&mut self, url: &Url, is_fe_toml: bool) -> Vec<Url> {
        if is_fe_toml {
            self.prepare_workspace();
            return Vec::new();
        }
        if is_embedded_builtin(url) {
            return Vec::new();
        }
        if self.db.workspace().get(&self.db, url).is_none() {
            self.db
                .generation_inputs()
                .clear_files(&mut self.db, std::slice::from_ref(url));
            self.generation_errors.remove(url);
        }
        let Some(ingot) = self.db.workspace().containing_ingot(&self.db, url.clone()) else {
            return Vec::new();
        };
        if ingot.kind(&self.db) == IngotKind::StandAlone {
            self.prepare_standalone_file(url);
            return Vec::new();
        }
        let root = ingot.base(&self.db).clone();
        let affected = self.dependent_package_roots(&root);
        self.prepare_package_roots(&affected);

        let mut extra_diagnostic_urls = Vec::new();
        for dep_root in affected {
            if dep_root == root {
                continue;
            }
            if let Some(first_source) = self.package_source_urls(&dep_root).into_iter().next() {
                extra_diagnostic_urls.push(first_source);
            }
        }
        extra_diagnostic_urls
    }

    /// Spawn CPU-bound work on the worker pool with a cloned database (salsa snapshot).
    ///
    /// The closure receives a `DriverDataBase` snapshot that shares cached query
    /// results with the main database but can safely run on a separate thread.
    /// Returns a future resolving to `Ok(T)` on success, `Err(WorkerError::Panicked)`
    /// if the closure panicked (the message is the best-effort extracted panic
    /// payload), or `Err(WorkerError::Cancelled)` if the oneshot was cancelled
    /// before the worker finished.
    ///
    /// The worker closure's panic is caught via `catch_unwind` + `AssertUnwindSafe`.
    /// Salsa's `Cancelled` is re-raised so salsa's built-in query cancellation
    /// mechanics still work — callers will see cancellation as a panic at the
    /// tokio join boundary, which will surface here as `WorkerError::Panicked`
    /// containing the cancelled marker. (Diagnostics handlers that need to
    /// distinguish cancellation from other panics should check the message.)
    pub fn spawn_on_workers<F, T>(
        &self,
        f: F,
    ) -> impl std::future::Future<Output = Result<T, WorkerError>> + 'static
    where
        F: FnOnce(&DriverDataBase) -> T + Send + 'static,
        T: Send + 'static,
    {
        let (tx, rx) = futures::channel::oneshot::channel();
        let db = self.db.clone();
        self.workers.handle().spawn_blocking(move || {
            // catch_unwind the actual work so a panic inside `f` becomes a
            // logged, observable error instead of a dropped tx that looks like
            // normal cancellation to the caller.
            let outcome = panic::catch_unwind(AssertUnwindSafe(|| f(&db)));
            drop(db); // Release salsa snapshot before sending result

            let result: Result<T, WorkerError> = match outcome {
                Ok(value) => Ok(value),
                Err(panic_payload) => {
                    let msg = panic_payload
                        .downcast_ref::<&str>()
                        .copied()
                        .map(ToOwned::to_owned)
                        .or_else(|| panic_payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "<non-string panic>".to_owned());
                    tracing::error!("spawn_on_workers closure panicked: {msg}");
                    Err(WorkerError::Panicked(msg))
                }
            };
            let _ = tx.send(result);
        });

        async move {
            match rx.await {
                Ok(result) => result,
                Err(_cancelled) => Err(WorkerError::Cancelled),
            }
        }
    }
}

fn normalize_file_uri(uri: Url) -> Url {
    if uri.scheme() != "file" {
        return uri;
    }

    let Ok(path) = uri.to_file_path() else {
        return uri;
    };

    Url::from_file_path(&path).unwrap_or(uri)
}

#[cfg(test)]
mod tests {
    use super::{Backend, WorkerError, normalize_file_uri};
    use async_lsp::MainLoop;
    use async_lsp::router::Router;
    use common::{InputDb, generation::plans_for, ingot::Stage};
    use url::Url;

    #[test]
    fn normalize_file_uri_leaves_non_file_urls_unchanged() {
        let uri = Url::parse("fe-builtin://core/src/lib.fe").unwrap();
        assert_eq!(normalize_file_uri(uri.clone()), uri);
    }

    #[cfg(windows)]
    #[test]
    fn normalize_file_uri_canonicalizes_percent_encoded_drive_paths() {
        let client_uri = Url::parse("file:///c%3A/Users/sean/Downloads/erc20/src/lib.fe").unwrap();
        let expected = Url::from_file_path(r"C:\Users\sean\Downloads\erc20\src\lib.fe").unwrap();

        assert_eq!(normalize_file_uri(client_uri), expected);
    }

    /// Construct a Backend wired to a dummy ClientSocket for unit testing.
    /// The MainLoop is dropped immediately — we never run it. Backend only
    /// stores the client socket; it doesn't send anything through it during
    /// these tests.
    fn test_backend() -> Backend {
        let (_main_loop, client_socket) = MainLoop::new_server(|_client| Router::<()>::new(()));
        Backend::new(client_socket, None, None, None)
    }

    fn write_shared_derive_workspace() -> (tempfile::TempDir, Url) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        std::fs::write(
            root.join("fe.toml"),
            "[workspace]\nmembers = [\"application_a\", \"application_b\"]\n",
        )
        .unwrap();
        let leaf = r#"unsafe const fn raw() -> u256 { 7 }
pub const fn through() -> u256 { unsafe { raw() } }
pub const VALUE: u256 = through()
"#;
        let shared = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

pub trait Tag { const fn tag() -> u256 }
pub struct Subject {}
struct Provider {}

impl Derive<trait Tag> for Provider {
    const fn derive(_ subject: Type) -> Code<Item> {
        if leaf::VALUE == 7 {
            quote { const fn tag() -> u256 { 7 } }
        } else {
            quote { const fn tag() -> u256 { 9 } }
        }
    }
}

impl Tag for Subject with (Provider)
"#;
        let app = "use shared::{Subject, Tag}\npub const fn answer() -> u256 { <Subject as Tag>::tag() }\n";
        for (name, dependency, source) in [
            ("leaf", "", leaf),
            (
                "shared",
                "leaf = { path = \"../leaf\", allow_unsafe = true }",
                shared,
            ),
            (
                "application_a",
                "shared = { path = \"../shared\", allow_unsafe = true }",
                app,
            ),
            ("application_b", "shared = { path = \"../shared\" }", app),
        ] {
            let package = root.join(name);
            std::fs::create_dir_all(package.join("src")).unwrap();
            std::fs::write(
                package.join("fe.toml"),
                format!("[ingot]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[dependencies]\n{dependency}\n"),
            )
            .unwrap();
            std::fs::write(package.join("src/lib.fe"), source).unwrap();
        }
        (temp, Url::from_directory_path(root).unwrap())
    }

    #[test]
    fn editing_one_workspace_application_keeps_other_active_derive_denials() {
        let (_temp, workspace) = write_shared_derive_workspace();
        let mut backend = test_backend();
        backend.project_ingots = driver::discover_and_init(&mut backend.db, &workspace).ingot_urls;
        for name in ["application_a", "application_b"] {
            let root = workspace.join(&format!("{name}/")).unwrap();
            assert!(backend.project_ingots.contains(&root));
        }
        let shared = workspace.join("shared/src/lib.fe").unwrap();
        let check_denial = |backend: &Backend| {
            let source = backend.db.workspace().get(&backend.db, &shared).unwrap();
            let error = backend
                .generation_error_for_url(&shared)
                .expect("application B still denies the shared package's derive");
            let report = error.located(&backend.db);
            assert!(
                report.contains("16-0015") && report.contains("application_b"),
                "{report}"
            );
            assert!(plans_for(&backend.db, source, Stage::Prepared).is_none());
        };
        backend.prepare_workspace();
        check_denial(&backend);

        let app = workspace.join("application_a/src/lib.fe").unwrap();
        let file = backend.db.workspace().get(&backend.db, &app).unwrap();
        let edited = format!(
            "{}\npub fn extra() -> u256 {{ 1 }}\n",
            file.text(&backend.db)
        );
        backend
            .db
            .workspace()
            .update(&mut backend.db, app.clone(), edited);
        backend.prepare_after_change(&app, false);
        check_denial(&backend);
    }

    #[test]
    fn explicitly_requested_application_ignores_a_loaded_inactive_sibling() {
        let (_temp, workspace) = write_shared_derive_workspace();
        let a = workspace.join("application_a/").unwrap();
        let b = workspace.join("application_b/").unwrap();
        let shared = workspace.join("shared/src/lib.fe").unwrap();
        let mut backend = test_backend();
        assert!(!driver::init_ingot(&mut backend.db, &a));
        assert!(!driver::init_ingot(&mut backend.db, &b));
        backend.project_ingots = vec![a.clone()];
        backend.prepare_package_roots(std::slice::from_ref(&a));
        let check_allowed = |backend: &Backend| {
            let source = backend.db.workspace().get(&backend.db, &shared).unwrap();
            assert!(plans_for(&backend.db, source, Stage::Prepared).is_some());
            assert!(backend.generation_error_for_url(&shared).is_none());
        };
        check_allowed(&backend);
        let app = a.join("src/lib.fe").unwrap();
        let file = backend.db.workspace().get(&backend.db, &app).unwrap();
        let edited = format!(
            "{}\npub fn extra() -> u256 {{ 1 }}\n",
            file.text(&backend.db)
        );
        backend
            .db
            .workspace()
            .update(&mut backend.db, app.clone(), edited);
        backend.prepare_after_change(&app, false);
        check_allowed(&backend);
    }

    #[test]
    fn preparation_unwind_clears_a_dependency_interface_and_recovers() {
        let (_temp, workspace) = write_shared_derive_workspace();
        let app = workspace.join("application_a/").unwrap();
        let shared = workspace.join("shared/src/lib.fe").unwrap();
        let mut backend = test_backend();
        assert!(!driver::init_ingot(&mut backend.db, &app));
        backend.prepare_package_roots(std::slice::from_ref(&app));
        let file = backend.db.workspace().get(&backend.db, &shared).unwrap();
        let [interface] = plans_for(&backend.db, file, Stage::Prepared)
            .unwrap()
            .members
            .values()
            .map(|plan| plan.interface_only().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .expect("one prepared request");

        // The same write-set input passed by prepare_package_roots.
        let clear_urls = backend.package_source_urls(&app);
        let result = backend.run_guarded_preparation::<(), _>(&clear_urls, |db| {
            db.generation_inputs()
                .replace_files(db, std::slice::from_ref(&shared), &[interface]);
            assert!(plans_for(db, file, Stage::ClosedInterface).is_some());
            panic!("interrupted after installing a dependency interface");
        });
        assert!(result.is_none());
        let leaked = plans_for(&backend.db, file, Stage::ClosedInterface).is_some()
            || plans_for(&backend.db, file, Stage::Prepared).is_some();

        backend.prepare_package_roots(std::slice::from_ref(&app));
        assert!(plans_for(&backend.db, file, Stage::Prepared).is_some());
        assert!(backend.generation_error_for_url(&shared).is_none());
        assert!(
            !leaked,
            "the interrupted dependency interface remained in the database"
        );
    }

    /// Regression test: `spawn_on_workers` must `catch_unwind` inside the
    /// blocking closure so that panics in the worker surface as a
    /// `WorkerError::Panicked` carrying the panic message — not a silent
    /// oneshot cancellation indistinguishable from legitimate cancellation.
    ///
    /// Before this was fixed, a panic caused `tx` to drop without sending,
    /// the receiver saw `Canceled`, and all 5 `spawn_on_workers` callers
    /// logged some variant of "worker cancelled" with no panic message.
    /// That made real analysis-pipeline bugs invisible to both users and
    /// logs — the worst kind of silent failure.
    ///
    /// `multi_thread` flavor is required because `Backend` owns a nested
    /// tokio runtime; see the closing `spawn_blocking(drop(backend))` below
    /// for the other half of that accommodation — the runtime's Drop impl
    /// blocks, so we move the drop off the async context.
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn spawn_on_workers_surfaces_panics() {
        let backend = test_backend();

        let result: Result<(), WorkerError> = backend
            .spawn_on_workers::<_, ()>(|_db| {
                panic!("intentional test panic: __spawn_on_workers_panic_probe__");
            })
            .await;

        match result {
            Err(WorkerError::Panicked(msg)) => {
                assert!(
                    msg.contains("__spawn_on_workers_panic_probe__"),
                    "panic message should be threaded through to the caller; \
                     expected to contain the probe marker, got: {msg:?}"
                );
            }
            Err(WorkerError::Cancelled) => {
                panic!(
                    "regression: panicking worker surfaced as Cancelled — \
                     spawn_on_workers is no longer catching panics. Check \
                     backend/mod.rs::spawn_on_workers for a missing catch_unwind."
                );
            }
            Ok(()) => {
                panic!("worker closure panicked but caller got Ok — this is impossible");
            }
        }

        // Backend owns a nested tokio::runtime::Runtime (`workers`) whose
        // `Drop` performs a blocking shutdown. Dropping from within an async
        // context triggers "Cannot drop a runtime in a context where blocking
        // is not allowed", so move the drop onto a dedicated blocking thread.
        tokio::task::spawn_blocking(move || drop(backend))
            .await
            .expect("backend drop task panicked");
    }

    /// Happy path: a non-panicking closure returns its value through the
    /// new double-unwrap path unchanged.
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn spawn_on_workers_returns_value_on_success() {
        let backend = test_backend();

        let result: Result<u64, WorkerError> = backend.spawn_on_workers(|_db| 42u64).await;

        assert!(matches!(result, Ok(42)), "expected Ok(42), got {result:?}");

        tokio::task::spawn_blocking(move || drop(backend))
            .await
            .expect("backend drop task panicked");
    }
}
