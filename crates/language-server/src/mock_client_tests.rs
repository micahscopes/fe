//! Integration tests using a mock LSP client connected to the real server.
//!
//! These tests exercise the full pipeline: actor → diagnostics batching →
//! request handling, verifying the server survives malformed edits.

use async_lsp::concurrency::ConcurrencyLayer;
use async_lsp::lsp_types::notification::{LogMessage, PublishDiagnostics, ShowMessage};
use async_lsp::lsp_types::*;
use async_lsp::server::LifecycleLayer;
use async_lsp::{LanguageServer, MainLoop};
use common::InputDb;
use futures::AsyncReadExt;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use tokio_util::compat::TokioAsyncReadCompatExt;
use tower::ServiceBuilder;
use tracing::instrument::WithSubscriber;

use crate::{
    backend::Backend,
    functionality::handlers::{self, FilesNeedDiagnostics, NeedsDiagnostics},
    lsp_actor::LspActor,
    server::setup,
};

const DUPLEX_BUF: usize = 64 << 10;
const WAIT_TIMEOUT: Duration = Duration::from_secs(20);

// Registered only in this test harness. A reply reads the actor's database,
// so tests can wait for an edit to be applied before checking its features.
enum DocumentTextRequest {}

impl request::Request for DocumentTextRequest {
    type Params = Url;
    type Result = Option<String>;
    const METHOD: &'static str = "experimental/fe_test_document_text";
}

// Registered only in this test harness. Keeps the actor thread busy for the given
// number of milliseconds, as a long start-up check does.
enum BusyActorRequest {}

impl request::Request for BusyActorRequest {
    type Params = u64;
    type Result = ();
    const METHOD: &'static str = "experimental/fe_test_busy_actor";
}

// Registered only in this test harness. Holds the state of the server for the
// given number of milliseconds without blocking the actor thread, as `initialized`
// does while it waits for the client to answer a registration.
enum HoldStateRequest {}

impl request::Request for HoldStateRequest {
    type Params = u64;
    type Result = ();
    const METHOD: &'static str = "experimental/fe_test_hold_state";
}

enum DocumentDiagnosticsRequest {}

impl request::Request for DocumentDiagnosticsRequest {
    type Params = Url;
    type Result = ();
    const METHOD: &'static str = "experimental/fe_test_document_diagnostics";
}

// ---------------------------------------------------------------------------
// Fixture helpers
// ---------------------------------------------------------------------------

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test_files")
        .join("single_ingot")
}

fn fixture_url() -> Url {
    Url::from_directory_path(fixture_path()).unwrap()
}

fn lib_url() -> Url {
    Url::from_file_path(fixture_path().join("src").join("lib.fe")).unwrap()
}

// ---------------------------------------------------------------------------
// MockLspClient — a test harness for driving the real fe language server
// ---------------------------------------------------------------------------

/// Collected diagnostics for a single URI publish event.
#[derive(Debug, Clone)]
pub struct PublishedDiagnostics {
    pub uri: Url,
    pub diagnostics: Vec<Diagnostic>,
}

/// A mock LSP client connected to the real fe language server via duplex pipe.
///
/// Use `MockLspClient::start()` to spin up, then call helper methods to drive
/// the protocol. Diagnostics and server log messages are collected automatically
/// for inspection.
pub struct MockLspClient {
    server: async_lsp::ServerSocket,
    diagnostics: Arc<Mutex<Vec<PublishedDiagnostics>>>,
    diagnostics_changed: Arc<Notify>,
    log_messages: Arc<Mutex<Vec<LogMessageParams>>>,
    shown_messages: Arc<Mutex<Vec<ShowMessageParams>>>,
    shown_message_changed: Arc<Notify>,
    _srv_handle: tokio::task::JoinHandle<()>,
    _cli_handle: tokio::task::JoinHandle<()>,
    // Holds the tracing subscriber default-guard installed for this test. Dropped
    // when the client is dropped, which resets the thread-local dispatch.
    _logging_guard: Option<tracing::subscriber::DefaultGuard>,
}

impl MockLspClient {
    /// Spawn the real server and connect a mock client.
    pub async fn start() -> Self {
        let (server_main, server_client_socket) = MainLoop::new_server(|client| {
            let mut lsp_service = setup(client, "test-actor".to_string());
            lsp_service.primary.handle_request::<DocumentTextRequest>(
                |backend: &Backend, uri: Url| {
                    let uri = backend.map_client_uri_to_internal(uri);
                    let text = backend
                        .db
                        .workspace()
                        .get(&backend.db, &uri)
                        .map(|file| file.text(&backend.db).clone());
                    async move { Ok(text) }
                },
            );
            lsp_service.primary.handle_request::<BusyActorRequest>(
                |_backend: &Backend, milliseconds: u64| {
                    std::thread::sleep(Duration::from_millis(milliseconds));
                    async move { Ok(()) }
                },
            );
            lsp_service.primary.handle_request::<HoldStateRequest>(
                async |_backend: &Backend, milliseconds: u64| {
                    async_std::task::sleep(Duration::from_millis(milliseconds)).await;
                    Ok(())
                },
            );
            lsp_service
                .primary
                .handle_request_mut::<DocumentDiagnosticsRequest>(
                    async |backend: &mut Backend, uri: Url| {
                        handlers::handle_files_need_diagnostics(
                            backend,
                            FilesNeedDiagnostics(vec![NeedsDiagnostics(uri)]),
                        )
                        .await
                    },
                );
            ServiceBuilder::new()
                .layer(LifecycleLayer::default())
                .layer(ConcurrencyLayer::default())
                .service(lsp_service)
        });

        // Install the production tracing subscriber on the current (test) thread
        // using the server's ClientSocket. This routes `tracing::warn!` /
        // `tracing::info!` calls from the LSP main loop (including
        // `setup_unhandled`) through `ClientSocketWriter`, which emits them as
        // `window/logMessage` notifications the mock client captures below.
        //
        // `set_default` is thread-local; `#[tokio::test]` uses a current-thread
        // runtime by default, and we use `.with_current_subscriber()` on the
        // spawned server task below to ensure the dispatch follows the future.
        let logging_guard = crate::logging::setup_default_subscriber(server_client_socket);

        let (server_stream, client_stream) = tokio::io::duplex(DUPLEX_BUF);
        let (srv_rx, srv_tx) = server_stream.compat().split();
        let srv_handle = tokio::spawn(
            async move {
                if let Err(e) = server_main.run_buffered(srv_rx, srv_tx).await {
                    tracing::debug!("test server loop exited: {e:?}");
                }
            }
            .with_current_subscriber(),
        );

        let diagnostics: Arc<Mutex<Vec<PublishedDiagnostics>>> = Arc::new(Mutex::new(Vec::new()));
        let diag_collector = diagnostics.clone();
        let diagnostics_changed = Arc::new(Notify::new());
        let diag_notify = diagnostics_changed.clone();

        let log_messages: Arc<Mutex<Vec<LogMessageParams>>> = Arc::new(Mutex::new(Vec::new()));
        let log_collector = log_messages.clone();
        let shown_messages: Arc<Mutex<Vec<ShowMessageParams>>> = Arc::new(Mutex::new(Vec::new()));
        let shown_collector = shown_messages.clone();
        let shown_message_changed = Arc::new(Notify::new());
        let shown_notify = shown_message_changed.clone();

        let (client_main, server_socket) = MainLoop::new_client(move |_| {
            let diags = diag_collector.clone();
            let logs = log_collector;
            let mut router = async_lsp::router::Router::new(());
            router
                .notification::<PublishDiagnostics>(move |_, params| {
                    diags.lock().unwrap().push(PublishedDiagnostics {
                        uri: params.uri,
                        diagnostics: params.diagnostics,
                    });
                    diag_notify.notify_one();
                    ControlFlow::Continue(())
                })
                // Capture server-side tracing output delivered via window/logMessage
                // so tests can assert on the log levels and messages the server emits.
                .notification::<LogMessage>(move |_, params| {
                    logs.lock().unwrap().push(params);
                    ControlFlow::Continue(())
                })
                .notification::<ShowMessage>(move |_, params| {
                    shown_collector.lock().unwrap().push(params);
                    shown_notify.notify_one();
                    ControlFlow::Continue(())
                })
                // Silently absorb any other server notifications
                .unhandled_notification(|_, _| ControlFlow::Continue(()));
            ServiceBuilder::new().service(router)
        });
        let (cli_rx, cli_tx) = client_stream.compat().split();
        let cli_handle = tokio::spawn(async move {
            let _ = client_main.run_buffered(cli_rx, cli_tx).await;
        });

        Self {
            server: server_socket,
            diagnostics,
            diagnostics_changed,
            log_messages,
            shown_messages,
            shown_message_changed,
            _srv_handle: srv_handle,
            _cli_handle: cli_handle,
            _logging_guard: logging_guard,
        }
    }

    /// Run the initialize + initialized handshake with the test fixture workspace.
    pub async fn initialize(&mut self) {
        self.initialize_at(fixture_url()).await;
    }

    /// Run the initialize + initialized handshake with the workspace at `uri`.
    pub async fn initialize_at(&mut self, uri: Url) {
        self.server
            .initialize(InitializeParams {
                workspace_folders: Some(vec![WorkspaceFolder {
                    uri,
                    name: "test".into(),
                }]),
                ..Default::default()
            })
            .await
            .expect("initialize failed");
        self.server
            .initialized(InitializedParams {})
            .expect("initialized failed");
    }

    /// Notify the server that the file at `uri` changed on disk.
    pub fn file_changed(&mut self, uri: &Url) {
        self.file_event(uri, FileChangeType::CHANGED);
    }

    /// Notify the server that the file at `uri` was created, changed or deleted
    /// on disk.
    pub fn file_event(&mut self, uri: &Url, typ: FileChangeType) {
        self.server
            .did_change_watched_files(DidChangeWatchedFilesParams {
                changes: vec![FileEvent {
                    uri: uri.clone(),
                    typ,
                }],
            })
            .expect("didChangeWatchedFiles failed");
    }

    /// Notify the server that the editor saved the file at `uri`.
    pub fn did_save(&mut self, uri: &Url) {
        self.server
            .did_save(DidSaveTextDocumentParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                text: None,
            })
            .expect("didSave failed");
    }

    /// Wait until the server shows a message containing `text`, or give up.
    pub async fn wait_for_shown_message(&self, text: &str) -> bool {
        tokio::time::timeout(WAIT_TIMEOUT, async {
            loop {
                let notified = self.shown_message_changed.notified();
                if self
                    .shown_messages
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|shown| shown.message.contains(text))
                {
                    break;
                }
                notified.await;
            }
        })
        .await
        .is_ok()
    }

    /// Open a text document.
    pub fn did_open(&mut self, uri: &Url, text: &str) {
        self.server
            .did_open(DidOpenTextDocumentParams {
                text_document: TextDocumentItem {
                    uri: uri.clone(),
                    language_id: "fe".into(),
                    version: 1,
                    text: text.into(),
                },
            })
            .expect("didOpen failed");
    }

    /// Send a full-content text change.
    pub fn did_change(&mut self, uri: &Url, version: i32, text: &str) {
        self.server
            .did_change(DidChangeTextDocumentParams {
                text_document: VersionedTextDocumentIdentifier {
                    uri: uri.clone(),
                    version,
                },
                content_changes: vec![TextDocumentContentChangeEvent {
                    range: None,
                    range_length: None,
                    text: text.into(),
                }],
            })
            .expect("didChange failed");
    }

    /// Request formatting and return the result.
    pub async fn format(&mut self, uri: &Url) -> Result<Option<Vec<TextEdit>>, async_lsp::Error> {
        self.server
            .formatting(DocumentFormattingParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                options: FormattingOptions {
                    tab_size: 4,
                    insert_spaces: true,
                    ..Default::default()
                },
                work_done_progress_params: WorkDoneProgressParams::default(),
            })
            .await
    }

    /// Request hover.
    pub async fn hover(
        &mut self,
        uri: &Url,
        line: u32,
        character: u32,
    ) -> Result<Option<Hover>, async_lsp::Error> {
        self.server
            .hover(HoverParams {
                text_document_position_params: TextDocumentPositionParams {
                    text_document: TextDocumentIdentifier { uri: uri.clone() },
                    position: Position { line, character },
                },
                work_done_progress_params: WorkDoneProgressParams::default(),
            })
            .await
    }

    /// Return a snapshot of all diagnostics received so far.
    pub fn diagnostics(&self) -> Vec<PublishedDiagnostics> {
        self.diagnostics.lock().unwrap().clone()
    }

    /// Clear collected diagnostics.
    pub fn clear_diagnostics(&self) {
        self.diagnostics.lock().unwrap().clear();
    }

    /// Return a snapshot of all `window/logMessage` notifications received so far.
    #[allow(dead_code)]
    pub fn log_messages(&self) -> Vec<LogMessageParams> {
        self.log_messages.lock().unwrap().clone()
    }

    /// Return captured log messages filtered by MessageType.
    pub fn log_messages_of_type(&self, typ: MessageType) -> Vec<LogMessageParams> {
        self.log_messages
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.typ == typ)
            .cloned()
            .collect()
    }

    /// Clear captured log messages.
    pub fn clear_log_messages(&self) {
        self.log_messages.lock().unwrap().clear();
    }

    /// Wait until the actor has applied the expected document contents.
    pub async fn wait_for_text(&mut self, uri: &Url, expected: &str) {
        tokio::time::timeout(WAIT_TIMEOUT, async {
            loop {
                let text = self
                    .server
                    .request::<DocumentTextRequest>(uri.clone())
                    .await
                    .expect("document text request failed");
                if text.as_deref() == Some(expected) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("timed out waiting for document contents");
    }

    /// Wait for and analyze this edit before continuing. This preserves malformed
    /// intermediate-state coverage even when edits finish before the batch timer.
    pub async fn analyze(&mut self, uri: &Url, expected: &str) {
        self.wait_for_text(uri, expected).await;
        tokio::time::timeout(
            WAIT_TIMEOUT,
            self.server
                .request::<DocumentDiagnosticsRequest>(uri.clone()),
        )
        .await
        .expect("diagnostics timed out")
        .expect("diagnostics failed");
    }

    /// Request goto definition.
    pub async fn goto_definition(
        &mut self,
        uri: &Url,
        line: u32,
        character: u32,
    ) -> Result<Option<GotoDefinitionResponse>, async_lsp::Error> {
        self.server
            .definition(GotoDefinitionParams {
                text_document_position_params: TextDocumentPositionParams {
                    text_document: TextDocumentIdentifier { uri: uri.clone() },
                    position: Position { line, character },
                },
                partial_result_params: PartialResultParams::default(),
                work_done_progress_params: WorkDoneProgressParams::default(),
            })
            .await
    }

    /// Request completion.
    pub async fn completion(
        &mut self,
        uri: &Url,
        line: u32,
        character: u32,
    ) -> Result<Option<CompletionResponse>, async_lsp::Error> {
        self.server
            .completion(CompletionParams {
                text_document_position: TextDocumentPositionParams {
                    text_document: TextDocumentIdentifier { uri: uri.clone() },
                    position: Position { line, character },
                },
                context: None,
                partial_result_params: PartialResultParams::default(),
                work_done_progress_params: WorkDoneProgressParams::default(),
            })
            .await
    }

    /// Request document symbols.
    pub async fn document_symbols(
        &mut self,
        uri: &Url,
    ) -> Result<Option<DocumentSymbolResponse>, async_lsp::Error> {
        self.server
            .document_symbol(DocumentSymbolParams {
                text_document: TextDocumentIdentifier { uri: uri.clone() },
                partial_result_params: PartialResultParams::default(),
                work_done_progress_params: WorkDoneProgressParams::default(),
            })
            .await
    }

    /// Request references.
    pub async fn references(
        &mut self,
        uri: &Url,
        line: u32,
        character: u32,
    ) -> Result<Option<Vec<Location>>, async_lsp::Error> {
        self.server
            .references(ReferenceParams {
                text_document_position: TextDocumentPositionParams {
                    text_document: TextDocumentIdentifier { uri: uri.clone() },
                    position: Position { line, character },
                },
                context: ReferenceContext {
                    include_declaration: true,
                },
                partial_result_params: PartialResultParams::default(),
                work_done_progress_params: WorkDoneProgressParams::default(),
            })
            .await
    }

    /// Replay a sequence of edits, waiting for each to reach the actor.
    /// Each entry is the full file content at that point in time.
    pub async fn replay_edits(&mut self, uri: &Url, edits: &[&str]) {
        for (i, text) in edits.iter().enumerate() {
            self.did_change(uri, i as i32 + 2, text);
            self.analyze(uri, text).await;
        }
    }

    /// Replay edits without settling between them (simulates fast typing).
    pub fn replay_edits_burst(&mut self, uri: &Url, edits: &[&str]) {
        for (i, text) in edits.iter().enumerate() {
            self.did_change(uri, i as i32 + 2, text);
        }
    }

    /// Wait for a matching publish notification, including already collected ones.
    pub async fn wait_for_diagnostics(
        &self,
        matches: impl Fn(&PublishedDiagnostics) -> bool,
    ) -> bool {
        tokio::time::timeout(WAIT_TIMEOUT, async {
            loop {
                let notified = self.diagnostics_changed.notified();
                if self.diagnostics.lock().unwrap().iter().any(&matches) {
                    break;
                }
                notified.await;
            }
        })
        .await
        .is_ok()
    }

    /// Wait until a diagnostic with the given code appears for the URI, or give up.
    pub async fn wait_for_diagnostic_code(&self, uri: &Url, code: &str) -> bool {
        self.wait_for_diagnostics(|published| {
            &published.uri == uri
                && published.diagnostics.iter().any(|d| match &d.code {
                    Some(NumberOrString::String(s)) => s == code,
                    _ => false,
                })
        })
        .await
    }

    /// Return all diagnostics for a specific URI from the latest publish.
    pub fn diagnostics_for_uri(&self, uri: &Url) -> Vec<Diagnostic> {
        self.diagnostics()
            .into_iter()
            .filter(|d| &d.uri == uri)
            .flat_map(|d| d.diagnostics)
            .collect()
    }

    /// Shut down the server cleanly.
    pub async fn shutdown(mut self) {
        let _ = self.server.shutdown(()).await;
        let _ = self.server.exit(());
    }
}

// ---------------------------------------------------------------------------
// Tests — all scenarios share one server to avoid repeated cold salsa costs.
//
// Each `diagnostics_for_ingot()` call takes 1-7s on a salsa cache miss (full
// analysis pipeline). With 7 independent tests each spinning up their own
// server, the suite took ~160s. Sharing one server lets the first scenario
// warm the cache; subsequent scenarios hit it in ~5ms.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn mock_lsp_scenarios() {
    let mut client = MockLspClient::start().await;
    client.initialize().await;

    let uri = lib_url();
    client.did_open(&uri, "");
    client.wait_for_text(&uri, "").await;

    scenario_survives_malformed_edits_and_formats(&mut client, &uri).await;
    scenario_self_to_mut_self_keystrokes(&mut client, &uri).await;
    scenario_features_work_after_malformed_edits(&mut client, &uri).await;
    scenario_format_during_malformed_intermediate_states(&mut client, &uri).await;
    scenario_format_concurrent_with_diagnostics(&mut client, &uri).await;
    scenario_format_during_generic_struct_keystroke_sequence(&mut client, &uri).await;
    scenario_diagnostics_published_for_broken_code(&mut client).await;
    scenario_arithmetic_attr_reports_errors(&mut client, &uri).await;
    scenario_incomplete_attribute_is_reported_and_editing_continues(&mut client, &uri).await;
    scenario_contract_analysis_reports_errors(&mut client, &uri).await;
    scenario_payable_attr_reports_errors(&mut client, &uri).await;
    scenario_errors_reported_after_panic_recovery(&mut client, &uri).await;
    scenario_unhandled_notifications_do_not_warn(&mut client).await;

    client.shutdown().await;
}

/// Send malformed edits via replay_edits_burst, then verify formatting works.
async fn scenario_survives_malformed_edits_and_formats(client: &mut MockLspClient, uri: &Url) {
    let valid = "struct Foo { x: u256 }";
    client.did_change(uri, 100, valid);
    client.analyze(uri, valid).await;

    // Burst of malformed edits — no settling between them
    client.replay_edits_burst(
        uri,
        &[
            "struct Foo { x: }",
            "struct",
            "",
            "}{}{}{",
            "fn (",
            "impl { fn set(mself) }",
            "struct S<T, const N:",
        ],
    );

    client.analyze(uri, "struct S<T, const N:").await;

    // Restore valid text and verify formatting still works
    client.clear_diagnostics();
    client.did_change(uri, 110, valid);
    client.analyze(uri, valid).await;

    let result = client.format(uri).await;
    assert!(
        result.is_ok(),
        "formatting should succeed after malformed edits, got: {result:?}",
    );
}

/// Verify the server survives the `self` -> `mut self` keystroke sequence.
async fn scenario_self_to_mut_self_keystrokes(client: &mut MockLspClient, uri: &Url) {
    let template = |param: &str| {
        format!(
            "struct Foo {{ x: u256 }}\nimpl Foo {{\n    fn set({param}, val: u256) {{\n        self.x = val\n    }}\n}}"
        )
    };

    client.did_change(uri, 200, &template("self"));
    client.analyze(uri, &template("self")).await;

    let edits: Vec<String> = ["mself", "muself", "mutself", "mut self"]
        .iter()
        .map(|s| template(s))
        .collect();
    let edit_refs: Vec<&str> = edits.iter().map(|s| s.as_str()).collect();
    client.replay_edits(uri, &edit_refs).await;

    let result = client.format(uri).await;
    assert!(result.is_ok(), "server should survive keystroke sequence");
}

/// Verify hover, goto, and completion all work after broken edits.
async fn scenario_features_work_after_malformed_edits(client: &mut MockLspClient, uri: &Url) {
    let code = "struct Foo {\n    x: u256\n}\nfn bar() -> Foo {\n    return Foo(x: 1)\n}";
    client.did_change(uri, 300, code);
    client.analyze(uri, code).await;

    // Break it, then fix it
    client.replay_edits_burst(uri, &["}{}{", ""]);
    client.analyze(uri, "").await;
    client.did_change(uri, 310, code);
    client.analyze(uri, code).await;

    // Hover on "Foo" in the return type (line 3, char 13)
    let hover_result = client.hover(uri, 3, 13).await;
    assert!(hover_result.is_ok(), "hover should work after recovery");

    // Goto definition on "Foo" in the return type
    let goto_result = client.goto_definition(uri, 3, 13).await;
    assert!(goto_result.is_ok(), "goto should work after recovery");

    // Completion at end of "return Foo(" (line 4)
    let comp_result = client.completion(uri, 4, 15).await;
    assert!(comp_result.is_ok(), "completion should work after recovery");

    // Document symbols
    let syms_result = client.document_symbols(uri).await;
    assert!(
        syms_result.is_ok(),
        "document_symbols should work after recovery"
    );

    // References on "Foo" (line 0, char 7)
    let refs_result = client.references(uri, 0, 7).await;
    assert!(refs_result.is_ok(), "references should work after recovery");
}

/// Format during malformed intermediate states (reproduces Sean's crash).
async fn scenario_format_during_malformed_intermediate_states(
    client: &mut MockLspClient,
    uri: &Url,
) {
    let template = |param: &str| {
        format!(
            "struct Foo {{ x: u256 }}\nimpl Foo {{\n    fn set({param}, val: u256) {{\n        self.x = val\n    }}\n}}"
        )
    };

    client.did_change(uri, 400, &template("self"));
    client.analyze(uri, &template("self")).await;

    // Simulate typing while formatting is triggered at each step
    let intermediates = ["mself", "muself", "mutself", "mut self"];
    for (i, param) in intermediates.iter().enumerate() {
        client.did_change(uri, 401 + i as i32, &template(param));
        let fmt_result = client.format(uri).await;
        assert!(
            fmt_result.is_ok(),
            "formatting should not crash on intermediate state '{param}', got: {fmt_result:?}"
        );
    }

    // Also test partial generic definitions with format interleaved
    let generic_steps = [
        "struct S<",
        "struct S<T,",
        "struct S<T, const",
        "struct S<T, const N:",
    ];
    for (i, code) in generic_steps.iter().enumerate() {
        client.did_change(uri, 410 + i as i32, code);
        let fmt_result = client.format(uri).await;
        assert!(
            fmt_result.is_ok(),
            "formatting should not crash on partial generic '{code}', got: {fmt_result:?}"
        );
    }
}

/// Format races with diagnostics computation (format-on-save scenario).
async fn scenario_format_concurrent_with_diagnostics(client: &mut MockLspClient, uri: &Url) {
    client.did_change(uri, 500, "struct Foo { x: u256 }");
    client.analyze(uri, "struct Foo { x: u256 }").await;

    // Send broken edits and IMMEDIATELY format without settling —
    // diagnostics are still being computed when format arrives
    for i in 0..5i32 {
        let broken_code = match i % 5 {
            0 => "struct Foo { x: }",
            1 => "}{}{}{",
            2 => "impl { fn set(mself) }",
            3 => "struct S<T, const N:",
            _ => "fn (",
        };
        client.did_change(uri, 501 + i, broken_code);
        // No settle — format races with diagnostics computation
        let fmt_result = client.format(uri).await;
        assert!(
            fmt_result.is_ok(),
            "formatting should survive concurrent diagnostics, iteration {i}, got: {fmt_result:?}"
        );
    }
}

/// Type `struct S<T, const N: usize>` character by character with format
/// requests at each step (reproduces Sean's generic struct crash).
async fn scenario_format_during_generic_struct_keystroke_sequence(
    client: &mut MockLspClient,
    uri: &Url,
) {
    client.did_change(uri, 600, "");
    client.analyze(uri, "").await;

    let steps = [
        "s",
        "st",
        "str",
        "stru",
        "struc",
        "struct",
        "struct ",
        "struct S",
        "struct S<",
        "struct S<T",
        "struct S<T,",
        "struct S<T, ",
        "struct S<T, c",
        "struct S<T, co",
        "struct S<T, con",
        "struct S<T, cons",
        "struct S<T, const",
        "struct S<T, const ",
        "struct S<T, const N",
        "struct S<T, const N:",
        "struct S<T, const N: ",
        "struct S<T, const N: u",
        "struct S<T, const N: us",
        "struct S<T, const N: usi",
        "struct S<T, const N: usiz",
        "struct S<T, const N: usize",
        "struct S<T, const N: usize>",
    ];

    for (i, code) in steps.iter().enumerate() {
        client.did_change(uri, 601 + i as i32, code);
        let fmt_result = client.format(uri).await;
        assert!(
            fmt_result.is_ok(),
            "format crashed at step {i} '{code}': {fmt_result:?}"
        );
    }
}

/// Regression test: AttrMisusePass was absent from initialize_analysis_pass().
/// That caused invalid arithmetic attributes to surface in CLI diagnostics while
/// silently disappearing from the language server.
async fn scenario_arithmetic_attr_reports_errors(client: &mut MockLspClient, uri: &Url) {
    client.clear_diagnostics();
    client.did_change(
        uri,
        750,
        r#"#[arithmetic = checked]
fn bad() {}"#,
    );

    let found = client.wait_for_diagnostic_code(uri, "12-0002").await;
    assert!(
        found,
        "expected error 12-0002 (invalid arithmetic attribute form) — \
         AttrMisusePass must be registered in initialize_analysis_pass(); \
         got: {:?}",
        client.diagnostics_for_uri(uri),
    );
}

/// Regression test: typing `#` before `[test]` made parser recovery loop without end,
/// which blocked the server for good. A document that is only `#` must get a
/// diagnostic, and the edit that completes the attribute must still be analyzed.
async fn scenario_incomplete_attribute_is_reported_and_editing_continues(
    client: &mut MockLspClient,
    uri: &Url,
) {
    client.clear_diagnostics();
    client.did_change(uri, 760, "#");
    let found = client
        .wait_for_diagnostics(|d| &d.uri == uri && !d.diagnostics.is_empty())
        .await;
    assert!(found, "expected a syntax error for a document that is `#`");

    let complete = "#[test]\nfn check() {}";
    client.clear_diagnostics();
    client.did_change(uri, 770, complete);
    client.analyze(uri, complete).await;
}

/// Regression test: ContractAnalysisPass was absent from initialize_analysis_pass().
/// BodyAnalysisPass explicitly skips contract bodies ("contract-specific analysis is
/// handled separately"), so errors in init/recv blocks were never reported by the LSP.
async fn scenario_contract_analysis_reports_errors(client: &mut MockLspClient, uri: &Url) {
    client.clear_diagnostics();
    // Contract with an unresolved effect: ContractAnalysisPass produces error 8-0051.
    // BodyAnalysisPass will NOT catch this — it only visits all_funcs(), not contract bodies.
    client.did_change(
        uri,
        800,
        r#"struct Store { value: u256 }

pub contract Broken {
    mut store: Store

    init() uses (mut nonexistent_effect) {
        store.value = 0
    }
}"#,
    );

    let found = client.wait_for_diagnostic_code(uri, "8-0051").await;
    assert!(
        found,
        "expected error 8-0051 (unresolved effect in contract init) — \
         ContractAnalysisPass must be registered in initialize_analysis_pass(); \
         got: {:?}",
        client.diagnostics_for_uri(uri),
    );
}

/// Regression test: AttrMisusePass was absent from initialize_analysis_pass().
/// Invalid `#[payable]` usages must be reported by the LSP, not just by `fe check`.
async fn scenario_payable_attr_reports_errors(client: &mut MockLspClient, uri: &Url) {
    client.clear_diagnostics();
    // `#[payable(foo)]` is invalid — the attribute takes no arguments (error 12-0002).
    client.did_change(
        uri,
        850,
        r#"struct Store { value: u256 }

pub contract BadPayable {
    mut store: Store

    #[payable(foo)]
    init() {
        store.value = 0
    }
}"#,
    );

    let found = client.wait_for_diagnostic_code(uri, "12-0002").await;
    assert!(
        found,
        "expected error 12-0002 (invalid #[payable] form) — \
         AttrMisusePass must be registered in initialize_analysis_pass(); \
         got: {:?}",
        client.diagnostics_for_uri(uri),
    );
}

/// Test that error diagnostics are still reported after a panic inside
/// `diagnostics_for_ingot`.
///
/// The outer `catch_unwind` in `handle_files_need_diagnostics` must absorb the
/// panic without killing the server actor. After recovery the diagnostics
/// pipeline must remain fully functional — error codes must still be emitted
/// for code sent after the panic.
async fn scenario_errors_reported_after_panic_recovery(client: &mut MockLspClient, uri: &Url) {
    // Arm the latch: the next handle_files_need_diagnostics call will panic.
    crate::lsp_diagnostics::FORCE_DIAGNOSTIC_PANIC.store(true, std::sync::atomic::Ordering::SeqCst);

    // Trigger a diagnostics run; the handler will hit the panic and the outer
    // catch_unwind in handle_files_need_diagnostics must absorb it.
    client.did_change(uri, 900, "struct TriggerDiag {}");
    tokio::time::sleep(Duration::from_millis(500)).await;

    // Verify the latch was actually consumed by this server and not stolen
    // by a concurrent test. If this fires, the test is racy.
    assert!(
        !crate::lsp_diagnostics::FORCE_DIAGNOSTIC_PANIC.load(std::sync::atomic::Ordering::SeqCst),
        "FORCE_DIAGNOSTIC_PANIC was not consumed — another test may have stolen it"
    );

    // After the panic, send code with a deterministic error code.
    // If the panic killed the diagnostics actor, this will time out.
    client.clear_diagnostics();
    client.did_change(
        uri,
        901,
        r#"pub contract StillReports {
    init() uses (mut ghost_effect) {
    }
}"#,
    );

    let found = client.wait_for_diagnostic_code(uri, "8-0051").await;
    assert!(
        found,
        "server must still emit error 8-0051 after a panic in diagnostics_for_ingot — \
         the outer catch_unwind in handle_files_need_diagnostics must keep \
         the actor alive; got: {:?}",
        client.diagnostics_for_uri(uri),
    );
}

/// Regression test: notifications for methods that Fe doesn't handle must not
/// produce WARN-level log messages to the client. Editors (Zed, VS Code, …)
/// routinely send `$/cancelRequest`, `$/setTrace`, `workspace/didChangeConfiguration`,
/// custom `experimental/*` methods, etc. These arriving at the server is
/// completely normal — it is not a warning condition and should not clutter the
/// client log stream.
///
/// At the time of writing, `server.rs::setup_unhandled` logs these at WARN, which
/// turns every editor session into a wall of noise that drowns out real errors.
async fn scenario_unhandled_notifications_do_not_warn(client: &mut MockLspClient) {
    // Custom notification type for a method no layer in the stack handles.
    // Using `experimental/*` keeps us clear of reserved LSP namespace.
    enum UnhandledTestNotification {}
    impl async_lsp::lsp_types::notification::Notification for UnhandledTestNotification {
        type Params = serde_json::Value;
        const METHOD: &'static str = "experimental/fe_test_unhandled";
    }

    client.clear_log_messages();

    client
        .server
        .notify::<UnhandledTestNotification>(serde_json::Value::Null)
        .expect("notify failed");
    // A round trip through the same stream ensures the notification was handled.
    client
        .server
        .request::<DocumentTextRequest>(lib_url())
        .await
        .expect("barrier request failed");

    let warns = client.log_messages_of_type(MessageType::WARNING);
    let offending: Vec<&LogMessageParams> = warns
        .iter()
        .filter(|m| m.message.contains("Unhandled notification"))
        .collect();

    assert!(
        offending.is_empty(),
        "sending an unknown notification must not emit WARN-level log messages — \
         `setup_unhandled` in server.rs should log at DEBUG so normal LSP traffic \
         (e.g. $/cancelRequest, experimental/*) does not flood the editor log. \
         got: {offending:?}"
    );
}

/// Verify diagnostics are published via the async pipeline.
async fn scenario_diagnostics_published_for_broken_code(client: &mut MockLspClient) {
    // Explicitly trigger diagnostics instead of relying on a previous scenario's
    // pending batch. Wait through the full actor -> batching -> publish pipeline.
    let uri = Url::from_file_path(fixture_path().join("src/foo.fe")).unwrap();
    client.clear_diagnostics();
    client.did_open(&uri, include_str!("../test_files/single_ingot/src/foo.fe"));
    let found = client
        .wait_for_diagnostics(|d| d.uri == uri && !d.diagnostics.is_empty())
        .await;
    assert!(
        found,
        "should receive non-empty diagnostics from the fixture ingot"
    );

    // Verify the diagnostics struct fields are populated
    let diags = client.diagnostics();
    let nonempty = diags.iter().find(|d| !d.diagnostics.is_empty()).unwrap();
    assert!(nonempty.uri.scheme() == "file");
    assert!(!nonempty.diagnostics[0].message.is_empty());
}

fn hover_text(hover: &Hover) -> String {
    match &hover.contents {
        HoverContents::Markup(content) => content.value.clone(),
        HoverContents::Scalar(marked) => match marked {
            MarkedString::String(text) => text.clone(),
            MarkedString::LanguageString(lang) => lang.value.clone(),
        },
        HoverContents::Array(items) => items
            .iter()
            .map(|item| match item {
                MarkedString::String(text) => text.clone(),
                MarkedString::LanguageString(lang) => lang.value.clone(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

async fn hover_at(client: &mut MockLspClient, uri: &Url, line: u32, character: u32) -> Hover {
    client
        .hover(uri, line, character)
        .await
        .expect("hover failed")
        .unwrap_or_else(|| panic!("expected hover result at {line}:{character}"))
}

/// Compiles only for the native target, so diagnostics tell the targets apart.
const NATIVE_ONLY: &str = r#"
#[cfg(target = "native")]
fn answer() -> i32 { 0 }

pub fn main() -> i32 { answer() }
"#;

fn write_ingot(dir: &std::path::Path, name: &str, target: &str, source: &str) -> (Url, Url) {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let config = dir.join("fe.toml");
    std::fs::write(
        &config,
        format!("[ingot]\nname = \"{name}\"\nversion = \"0.1.0\"\ntarget = \"{target}\"\n"),
    )
    .unwrap();
    let lib = dir.join("src/lib.fe");
    std::fs::write(&lib, source).unwrap();
    (
        Url::from_file_path(config).unwrap(),
        Url::from_file_path(lib).unwrap(),
    )
}

#[tokio::test]
async fn mock_lsp_checks_for_the_project_target() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (config, lib) = write_ingot(&root, "tool", "native", NATIVE_ONLY);
    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;

    client.did_open(&lib, NATIVE_ONLY);
    let clean =
        |published: &PublishedDiagnostics| published.uri == lib && published.diagnostics.is_empty();
    let errors = |published: &PublishedDiagnostics| {
        published.uri == lib && !published.diagnostics.is_empty()
    };
    assert!(client.wait_for_diagnostics(clean).await);
    assert!(client.diagnostics_for_uri(&lib).is_empty());

    client.clear_diagnostics();
    write_ingot(&root, "tool", "evm", NATIVE_ONLY);
    client.file_changed(&config);
    assert!(client.wait_for_diagnostics(errors).await);

    client.clear_diagnostics();
    write_ingot(&root, "tool", "native", NATIVE_ONLY);
    client.did_save(&config);
    assert!(client.wait_for_diagnostics(clean).await);

    let diagnostics = Arc::clone(&client.diagnostics);
    client.shutdown().await;
    let diagnostics = diagnostics.lock().unwrap();
    let unexpected = diagnostics.iter().find(|published| {
        !published
            .uri
            .to_file_path()
            .is_ok_and(|path| path.starts_with(&root))
    });
    assert!(
        unexpected.is_none(),
        "manifest changes should not publish diagnostics for embedded libraries: {unexpected:?}"
    );
}

#[tokio::test]
async fn mock_lsp_publishes_diagnostics_with_client_uris() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (_, lib) = write_ingot(&root, "tool", "native", NATIVE_ONLY);
    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;
    client.did_open(&lib, NATIVE_ONLY);
    assert!(client.wait_for_diagnostics(|d| d.uri == lib).await);
    client.clear_diagnostics();

    let core_source = Url::parse("builtin-core:/src/lib.fe").unwrap();
    client
        .server
        .request::<DocumentDiagnosticsRequest>(core_source)
        .await
        .unwrap();
    assert!(
        client
            .wait_for_diagnostics(|d| d.uri.path().ends_with("/core/src/lib.fe"))
            .await
    );
    let mapped_source = client
        .diagnostics()
        .into_iter()
        .find(|d| d.uri.scheme() == "file" && d.uri.path().ends_with("/core/src/lib.fe"))
        .unwrap()
        .uri;
    client
        .server
        .request::<DocumentDiagnosticsRequest>(mapped_source.clone())
        .await
        .unwrap();
    client
        .server
        .request::<DocumentDiagnosticsRequest>(Url::parse("builtin-core:/fe.toml").unwrap())
        .await
        .unwrap();

    let diagnostics = Arc::clone(&client.diagnostics);
    client.shutdown().await;
    let diagnostics = diagnostics.lock().unwrap();
    let internal = diagnostics
        .iter()
        .find(|d| matches!(d.uri.scheme(), "builtin-core" | "builtin-std"));
    assert!(internal.is_none(), "published internal URI: {internal:?}");
    assert_eq!(
        diagnostics
            .iter()
            .filter(|d| d.uri == mapped_source)
            .count(),
        3
    );
    assert!(diagnostics.iter().any(|d| {
        d.uri.scheme() == "file"
            && d.uri.path().ends_with("/core/fe.toml")
            && d.diagnostics.is_empty()
    }));
}

#[tokio::test]
async fn mock_lsp_rechecks_other_projects_after_target_change() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let tool = root.join("tool");
    let (config, tool_lib) = write_ingot(&tool, "tool", "native", NATIVE_ONLY);
    let (_, other_lib) = write_ingot(&root.join("other"), "other", "native", NATIVE_ONLY);
    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;
    for uri in [&tool_lib, &other_lib] {
        client.did_open(uri, NATIVE_ONLY);
        assert!(
            client
                .wait_for_diagnostics(|d| d.uri == *uri && d.diagnostics.is_empty())
                .await
        );
    }

    client.clear_diagnostics();
    write_ingot(&tool, "tool", "evm", NATIVE_ONLY);
    client.file_changed(&config);
    for uri in [&tool_lib, &other_lib] {
        assert!(
            client
                .wait_for_diagnostics(|d| d.uri == *uri && !d.diagnostics.is_empty())
                .await,
            "missing diagnostics for {uri}"
        );
    }
    client.shutdown().await;
}

#[tokio::test]
async fn mock_lsp_warns_about_projects_with_different_targets() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    write_ingot(&root.join("tool"), "tool", "native", NATIVE_ONLY);
    write_ingot(
        &root.join("contract"),
        "contract",
        "evm",
        "pub fn answer() -> u256 { 0 }\n",
    );
    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;
    assert!(
        client
            .wait_for_shown_message("target different machines")
            .await
    );
    client.shutdown().await;
}

#[tokio::test]
async fn mock_lsp_hover_shows_contract_field_layout_info() {
    let mut client = MockLspClient::start().await;
    client.initialize().await;

    let uri = lib_url();
    client.did_open(&uri, "");
    client.wait_for_text(&uri, "").await;

    let code = r#"msg M {
  #[selector = 0x01]
  Ping { amount: i32 } -> bool,
}

pub contract C {
  mut supply: i32

  recv M {
    Ping { amount } -> bool uses (mut supply) {
      supply += amount
      true
    }
  }
}
"#;
    client.did_change(&uri, 700, code);
    client.wait_for_text(&uri, code).await;

    let field_hover = hover_at(&mut client, &uri, 9, 39).await;
    let field_text = hover_text(&field_hover);
    assert!(
        field_text.contains("### Field Layout")
            && field_text.contains("#### Storage")
            && field_text.contains("- `0` bytes 0..4: `supply` (inline field, `i32`)"),
        "expected field hover to include layout info, got:\n{field_text}"
    );

    let alias_hover = hover_at(&mut client, &uri, 10, 7).await;
    let alias_text = hover_text(&alias_hover);
    assert!(
        alias_text.contains("### Field Layout")
            && alias_text.contains("- `0` bytes 0..4: `supply` (inline field, `i32`)"),
        "expected alias hover to include layout info, got:\n{alias_text}"
    );

    client.shutdown().await;
}

#[tokio::test]
async fn mock_lsp_hover_labels_contract_layout_sources() {
    let mut client = MockLspClient::start().await;
    client.initialize().await;

    let uri = lib_url();
    client.did_open(&uri, "");
    client.wait_for_text(&uri, "").await;

    let code = r#"use std::evm::StorageMap

struct CounterStore {
  global: u256,
  counts: StorageMap<u256, u256>,
}

pub contract Counter {
  mut store: CounterStore,
  mut foo: u256,
  mut baz: StorageMap<u256, u256>,
}
"#;
    client.did_change(&uri, 701, code);
    client.wait_for_text(&uri, code).await;

    let store_hover = hover_at(&mut client, &uri, 8, 7).await;
    let store_text = hover_text(&store_hover);
    assert!(
        store_text.contains("### Field Layout")
            && store_text.contains("- `0`: `store.global` (inline field, `u256`)")
            && store_text
                .contains("- `1`: `store.counts` (storage collection, `StorageMap<u256, u256>`)")
            && !store_text.contains("`baz`")
            && !store_text.contains("`foo`"),
        "expected source-labeled field layout, got:\n{store_text}"
    );

    let baz_hover = hover_at(&mut client, &uri, 10, 7).await;
    let baz_text = hover_text(&baz_hover);
    assert!(
        baz_text.contains("- `3`: `baz` (storage collection, `StorageMap<u256, u256>`)")
            && !baz_text.contains("slot:")
            && !baz_text.contains("root:"),
        "a map is reported at its own slot:\n{baz_text}"
    );

    let contract_hover = hover_at(&mut client, &uri, 7, 14).await;
    let contract_text = hover_text(&contract_hover);
    for line in [
        "- `0`: `store.global` (inline field, `u256`)",
        "- `1`: `store.counts` (storage collection, `StorageMap<u256, u256>`)",
        "- `2`: `foo` (inline field, `u256`)",
        "- `3`: `baz` (storage collection, `StorageMap<u256, u256>`)",
    ] {
        assert!(
            contract_text.contains(line),
            "missing `{line}` from contract layout:\n{contract_text}"
        );
    }
    let positions = ["store.global", "store.counts", "`foo`", "`baz`"]
        .map(|label| contract_text.find(label).unwrap());
    assert!(
        positions.is_sorted(),
        "contract entries should be ordered by assigned value:\n{contract_text}"
    );

    client.shutdown().await;
}

#[tokio::test]
async fn mock_lsp_hover_groups_contract_layout_by_address_space() {
    let mut client = MockLspClient::start().await;
    client.initialize().await;

    let uri = lib_url();
    client.did_open(&uri, "");
    client.wait_for_text(&uri, "").await;

    let code = r#"use std::evm::TSlot

pub contract Spaces {
  mut stored: u256,
  mut temporary: TSlot<u256>,
  immutable: u256,
}
"#;
    client.did_change(&uri, 702, code);
    client.wait_for_text(&uri, code).await;

    let hover = hover_at(&mut client, &uri, 2, 14).await;
    let text = hover_text(&hover);
    for section in [
        "#### Storage",
        "- `0`: `stored` (inline field, `u256`)",
        "#### Transient Storage",
        "- `0`: `temporary` (storage collection, `TSlot<u256>`)",
        "#### Immutable (Code)",
        "- `0`: `immutable` (inline field, `u256`)",
    ] {
        assert!(text.contains(section), "missing `{section}`:\n{text}");
    }
    assert!(!text.contains("#### Memory"));
    assert!(!text.contains("#### Calldata"));

    client.shutdown().await;
}

#[tokio::test]
async fn mock_lsp_hover_shows_indexed_layouts_and_transactional_failures() {
    let mut client = MockLspClient::start().await;
    client.initialize().await;

    let uri = lib_url();
    client.did_open(&uri, "");
    client.wait_for_text(&uri, "").await;

    let array_code = r#"pub contract C {
  mut values: [u256; 3]
}
"#;
    client.did_change(&uri, 710, array_code);
    client.wait_for_text(&uri, array_code).await;
    let array_hover = hover_at(&mut client, &uri, 1, 7).await;
    let array_text = hover_text(&array_hover);
    assert!(
        array_text.contains("- `0 + i0` (i0: 0..3): `values[i0]` (inline field, `u256`)"),
        "expected indexed inline details, got:\n{array_text}"
    );

    let invalid_code = r#"pub contract C {
  mut good: u256
  bad: [[u256; 0x80000000]; 0x10000000]
}
"#;
    client.did_change(&uri, 711, invalid_code);
    client.wait_for_text(&uri, invalid_code).await;
    let good_hover = hover_at(&mut client, &uri, 1, 7).await;
    let good_text = hover_text(&good_hover);
    assert!(
        good_text.contains("Unavailable because another contract field"),
        "expected transactional allocation status, got:\n{good_text}"
    );
    let bad_hover = hover_at(&mut client, &uri, 2, 3).await;
    let bad_text = hover_text(&bad_hover);
    assert!(
        bad_text.contains("Invalid: layout extent overflowed"),
        "expected primary layout failure, got:\n{bad_text}"
    );

    client.shutdown().await;
}

/// The start of the single definition goto finds at `position`, if any.
async fn definition_start(
    client: &mut MockLspClient,
    uri: &Url,
    position: Position,
) -> Option<Position> {
    match client
        .goto_definition(uri, position.line, position.character)
        .await
        .expect("goto failed")?
    {
        GotoDefinitionResponse::Scalar(location) => Some(location.range.start),
        response => panic!("expected one definition at {position:?}, got {response:?}"),
    }
}

/// A parameter pattern is written in its signature, but the body that binds
/// it records its references. Goto, hover and references find them there as
/// in a body's `let` or a closure's parameter, and the parameter's own name,
/// which source cannot write, is found nowhere.
#[tokio::test]
async fn mock_lsp_param_pattern_lookup() {
    let mut client = MockLspClient::start().await;
    client.initialize().await;

    let uri = lib_url();
    client.did_open(&uri, "");
    client.wait_for_text(&uri, "").await;

    let code = r#"struct Point {
    x: u256,
    y: u256,
}

struct Pair(u256, u256)

mod shapes {
    pub struct Square {
        pub side: u256,
    }
}

fn sum(_ (first, second): (u256, u256)) -> u256 {
    first + second + first
}

fn norm(_ Point { x, y }: Point) -> u256 {
    x + y
}

fn pair(_ Pair(lo, hi): Pair) -> u256 {
    lo + hi
}

fn area(_ shapes::Square { side }: shapes::Square) -> u256 {
    side * side
}

fn unpack(_ p: Point) -> u256 {
    let Point { x, y } = p
    let f = |(left, right): (u256, u256)| left + right
    let g = |Point { x, y }: Point| x + y
    f((x, y)) + g(Point { x, y })
}

pub contract Points {
    total: u256

    init(_ Point { x, y }: Point) uses (mut total) {
        total = x * y
    }
}
"#;
    client.did_change(&uri, 720, code);
    client.wait_for_text(&uri, code).await;

    let at = |needle: &str, delta: usize| {
        let offset = code.find(needle).unwrap() + delta;
        let line_start = code[..offset].rfind('\n').map_or(0, |idx| idx + 1);
        Position::new(
            code[..offset].matches('\n').count() as u32,
            (offset - line_start) as u32,
        )
    };

    // A path in a signature's pattern, and the same path in a body's `let`
    // and a closure's parameter.
    let point = at("struct Point", 7);
    for (path, definition) in [
        (at("norm(_ Point", 7), point),
        (at("init(_ Point", 7), point),
        (at("let Point", 4), point),
        (at("|Point", 1), point),
        (at("Pair(lo", 0), at("struct Pair", 7)),
        (at("shapes::Square {", 0), at("mod shapes", 4)),
        (at("shapes::Square {", 8), at("struct Square", 7)),
    ] {
        assert_eq!(
            definition_start(&mut client, &uri, path).await,
            Some(definition),
            "goto at {path:?}"
        );
        let hover = hover_at(&mut client, &uri, path.line, path.character).await;
        assert_eq!(
            hover.range.map(|range| range.start),
            Some(path),
            "hover range at {path:?}"
        );
    }
    let point_refs = client
        .references(&uri, point.line, point.character)
        .await
        .expect("references failed")
        .expect("references of `Point`");
    for path in [
        at("norm(_ Point", 7),
        at("init(_ Point", 7),
        at("let Point", 4),
    ] {
        let refs = client
            .references(&uri, path.line, path.character)
            .await
            .expect("references failed");
        assert_eq!(refs.as_ref(), Some(&point_refs), "references at {path:?}");
        assert!(
            point_refs
                .iter()
                .any(|location| location.range.start == path),
            "references of `Point` miss {path:?}: {point_refs:?}"
        );
    }

    // A name a signature's pattern binds hovers with its type, and its
    // references are those of its uses.
    for name in [
        at("first,", 0),
        at("lo,", 0),
        at("Square { side", 9),
        at("init(_ Point { x", 15),
    ] {
        let hover = hover_at(&mut client, &uri, name.line, name.character).await;
        let text = hover_text(&hover);
        assert!(text.ends_with(": u256\n```"), "hover at {name:?}: {text}");
    }
    let first = at("first,", 0);
    let decl_refs = client
        .references(&uri, first.line, first.character)
        .await
        .expect("references failed")
        .expect("references of `first`");
    let first_use = at("first +", 0);
    let use_refs = client
        .references(&uri, first_use.line, first_use.character)
        .await
        .expect("references failed");
    assert_eq!(
        decl_refs.len(),
        3,
        "the pattern and both uses: {decl_refs:?}"
    );
    assert_eq!(use_refs.as_ref(), Some(&decl_refs));

    // Nothing else in a parameter is a reference: not its `_`, its
    // pattern's punctuation, or its colon.
    for position in [
        at("_ (first", 0),
        at("(first", 0),
        at("): (u256", 1),
        at("|(left", 1),
        at("): (u256, u256)|", 1),
    ] {
        assert_eq!(
            definition_start(&mut client, &uri, position).await,
            None,
            "goto at {position:?}"
        );
        let hover = client
            .hover(&uri, position.line, position.character)
            .await
            .expect("hover failed");
        assert!(hover.is_none(), "hover at {position:?}: {hover:?}");
    }

    client.shutdown().await;
}

/// Regression test for the "goto def → freeze" bug observed in Zed.
///
/// # History
///
/// Log `2061701.log`, 2026-04-06: a burst of ~14 concurrent
/// `textDocument/definition` + `textDocument/typeDefinition` requests
/// arrived at the LSP within ~400µs after a goto-def click. The LSP
/// actor thread went to `futex_do_wait` and never came back. No panic,
/// no response.
///
/// # Root cause (fixed)
///
/// The bug was in `async-lsp::MainLoop::run`. When an incoming message
/// arrived, the outer `select_biased!` entered the `incoming.next()` arm
/// body, which ran a nested inner loop awaiting `dispatch_fut`.
/// `dispatch_fut` awaited `service.poll_ready`. If `ConcurrencyLayer`'s
/// semaphore was saturated, `poll_ready` returned `Pending`. The inner
/// loop only selected on `dispatch_fut` and `flush_fut` — it did NOT
/// poll `self.tasks`. For `poll_ready` to become ready a permit had to
/// release, which required an in-flight task to complete, which required
/// `self.tasks` to be polled, which the main loop couldn't do because it
/// was stuck inside the arm body. Classic "waker trapped behind a nested
/// await" deadlock.
///
/// The fix (in the local `async-lsp` checkout at
/// `~/hacker-stuff-2023/async-lsp`): `dispatch_message` now drains
/// `self.tasks` concurrently with `poll_ready` via disjoint field
/// borrows. Drained responses flow back to the outer loop alongside the
/// dispatch outcome as a `Vec<Message>`, and the outer loop feeds them
/// all to the outgoing sink before the next iteration. Details in the
/// `dispatch_message` doc comment in `async-lsp/src/lib.rs`.
///
/// # What this test does
///
/// Fires 72 concurrent LSP requests (24 positions × 3 request types)
/// against the mock client. `ConcurrencyLayer::default() == nproc`
/// means 16 permits on a typical dev box, so the burst pegs the
/// semaphore and forces `dispatch_message` down the drain-while-waiting
/// code path. If a regression re-introduces the inner-loop deadlock,
/// `tokio::time::timeout` catches it and the assertion fires with a
/// pointer to the exact lines in `async-lsp/src/lib.rs` that need
/// inspection.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repro_concurrent_goto_burst_does_not_deadlock() {
    let mut client = MockLspClient::start().await;
    client.initialize().await;

    let uri = lib_url();
    // Seed lib.fe with content that has multiple cross-file references
    // to `Why` defined in foo.fe — gives the LSP real cross-file targets
    // to chase when we fire goto-def.
    let lib_content = r#"use ingot::foo::Why

mod who {
  use super::Why
  pub mod what {
    pub fn how() {}
    pub mod how {
      use ingot::Why
      pub struct When {
        x: Why
      }
    }
  }
  pub struct Bar {
    x: Why
  }
}

fn bar() -> () {
    let y: Why
    let z = who::what::how
    let z: who::what::how::When
}"#;
    client.did_open(&uri, lib_content);
    client.wait_for_text(&uri, lib_content).await;

    // Fire a burst modeled on the Zed log: definition + hover + references
    // across several cursor positions. Each position hits a `Why`
    // identifier somewhere in lib.fe. The LSP should happily process all
    // of them; if the actor deadlocks, the outer timeout catches it.
    //
    // Positions are (line, col) pairs landing on identifiers in
    // `lib_content`. We re-use them multiple times to get 20+ requests
    // without calibrating precise offsets.
    let probe_positions = [
        (0, 16),  // Why in the top-level `use`
        (3, 13),  // Why in `use super::Why`
        (7, 17),  // Why in `use ingot::Why`
        (9, 11),  // Why in `x: Why` inside When
        (14, 9),  // Why in `x: Why` inside Bar
        (19, 11), // Why in `let y: Why`
        (20, 15), // how in `let z = who::what::how`
        (21, 20), // When in `let z: who::what::how::When`
    ];

    // Fire all the requests TRULY CONCURRENTLY, not sequentially. This
    // is what Zed does on a goto-def click — the log shows 14 requests
    // arriving within 400µs, well before any of them complete. Each
    // request goes over the wire as its own JSON-RPC message and the
    // actor's dispatch loop spawns one detached task per message.
    //
    // We clone the `ServerSocket` so we can issue multiple requests
    // without an `&mut self` bottleneck, then collect the resulting
    // futures and `join_all` them. The timeout catches the hang if the
    // actor deadlocks.
    // Fire >16 concurrent goto-definition requests at the server. 16 is the
    // default ConcurrencyLayer limit (nproc on our test box), so 18 requests
    // overflows the semaphore by 2 and triggers the `MainLoop::run` dispatch
    // deadlock described in the docstring above.
    let socket = client.server.clone();
    let mut request_futures: Vec<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>> =
        Vec::new();
    for _ in 0..3 {
        for &(line, col) in &probe_positions {
            let s1 = socket.clone();
            let uri1 = uri.clone();
            request_futures.push(Box::pin(async move {
                let _ = s1
                    .request::<async_lsp::lsp_types::request::GotoDefinition>(
                        GotoDefinitionParams {
                            text_document_position_params: TextDocumentPositionParams {
                                text_document: TextDocumentIdentifier { uri: uri1 },
                                position: Position {
                                    line,
                                    character: col,
                                },
                            },
                            partial_result_params: PartialResultParams::default(),
                            work_done_progress_params: WorkDoneProgressParams::default(),
                        },
                    )
                    .await;
            }));
            let s2 = socket.clone();
            let uri2 = uri.clone();
            request_futures.push(Box::pin(async move {
                let _ = s2
                    .request::<async_lsp::lsp_types::request::GotoTypeDefinition>(
                        async_lsp::lsp_types::request::GotoTypeDefinitionParams {
                            text_document_position_params: TextDocumentPositionParams {
                                text_document: TextDocumentIdentifier { uri: uri2 },
                                position: Position {
                                    line,
                                    character: col,
                                },
                            },
                            partial_result_params: PartialResultParams::default(),
                            work_done_progress_params: WorkDoneProgressParams::default(),
                        },
                    )
                    .await;
            }));
            let s3 = socket.clone();
            let uri3 = uri.clone();
            request_futures.push(Box::pin(async move {
                let _ = s3
                    .request::<async_lsp::lsp_types::request::HoverRequest>(HoverParams {
                        text_document_position_params: TextDocumentPositionParams {
                            text_document: TextDocumentIdentifier { uri: uri3 },
                            position: Position {
                                line,
                                character: col,
                            },
                        },
                        work_done_progress_params: WorkDoneProgressParams::default(),
                    })
                    .await;
            }));
        }
    }

    let total = request_futures.len();
    let burst = tokio::time::timeout(
        Duration::from_secs(15),
        futures::future::join_all(request_futures),
    )
    .await;

    assert!(
        burst.is_ok(),
        "{total} concurrent LSP requests deadlocked (no responses within 15s). \
         Root cause lives in async-lsp MainLoop::run at src/lib.rs:554-568: \
         the inner dispatch loop doesn't poll self.tasks while awaiting \
         dispatch_fut/poll_ready, so a saturated ConcurrencyLayer semaphore \
         never releases. See this test's docstring for the full analysis."
    );

    client.shutdown().await;
}

const OUTSIDE_SOURCE: &str = "fn g() -> u256 {\n    let x = 2\n    x\n}\n";

/// Writes a workspace with one member, `lib`. Files elsewhere under the root,
/// such as `scratch/*.fe`, are not loaded by the start-up scan.
fn write_workspace_with_outside_files(root: &std::path::Path) {
    std::fs::create_dir_all(root.join("lib/src")).unwrap();
    std::fs::create_dir_all(root.join("scratch")).unwrap();
    std::fs::write(root.join("fe.toml"), "[workspace]\nmembers = [\"lib\"]\n").unwrap();
    std::fs::write(
        root.join("lib/fe.toml"),
        "[ingot]\nname = \"lib\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(root.join("lib/src/lib.fe"), LIB_SOURCE).unwrap();
}

fn text_document(uri: &Url) -> TextDocumentIdentifier {
    TextDocumentIdentifier { uri: uri.clone() }
}

const LIB_SOURCE: &str = "pub fn f() -> u256 { 1 }\n";

/// A notification that changes a file of the workspace.
#[derive(Clone, Copy, Debug)]
enum FileNotification {
    Open,
    Change,
    WatchedCreated,
    WatchedChanged,
    WatchedDeleted,
    SavedManifest,
}

impl FileNotification {
    const ALL: [Self; 6] = [
        Self::Open,
        Self::Change,
        Self::WatchedCreated,
        Self::WatchedChanged,
        Self::WatchedDeleted,
        Self::SavedManifest,
    ];

    /// A symbol that a request after the notification must find, or must no
    /// longer find.
    fn symbol(self) -> (&'static str, bool) {
        match self {
            Self::Open => ("fn g", true),
            Self::Change => ("fn h", true),
            Self::WatchedCreated => ("fn created", true),
            Self::WatchedChanged => ("fn changed", true),
            Self::WatchedDeleted => ("fn f", false),
            Self::SavedManifest => ("fn extra", true),
        }
    }
}

fn has_symbol(
    response: Result<Option<DocumentSymbolResponse>, async_lsp::Error>,
    name: &str,
) -> bool {
    matches!(
        response,
        Ok(Some(DocumentSymbolResponse::Nested(symbols)))
            if symbols.iter().any(|symbol| symbol.name == name)
    )
}

/// Occupies the server with a request of the harness and waits 100 ms for the
/// server to start on it. The handle completes with the request.
async fn occupy_server<R>(
    client: &MockLspClient,
    milliseconds: u64,
) -> tokio::task::JoinHandle<Result<(), async_lsp::Error>>
where
    R: request::Request<Params = u64, Result = ()> + Send + 'static,
{
    let server = client.server.clone();
    let occupied = tokio::spawn(async move { server.request::<R>(milliseconds).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    occupied
}

/// Sends `notification` while the server is occupied with a request of type `R`,
/// and returns the answer to a request for the symbols of the file that the
/// notification is about, sent right after it.
async fn symbols_after<R>(
    notification: FileNotification,
) -> Result<Option<DocumentSymbolResponse>, async_lsp::Error>
where
    R: request::Request<Params = u64, Result = ()> + Send + 'static,
{
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    write_workspace_with_outside_files(&root);
    let lib = Url::from_file_path(root.join("lib/src/lib.fe")).unwrap();
    let opened = Url::from_file_path(root.join("scratch/opened.fe")).unwrap();
    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;
    client.wait_for_text(&lib, LIB_SOURCE).await;
    if matches!(notification, FileNotification::Change) {
        client.did_open(&opened, OUTSIDE_SOURCE);
        client.wait_for_text(&opened, OUTSIDE_SOURCE).await;
    }

    let occupied = occupy_server::<R>(&client, 500).await;
    let new_file = |name: &str, text: &str| {
        let path = root.join("lib/src").join(name);
        std::fs::write(&path, text).unwrap();
        Url::from_file_path(path).unwrap()
    };
    let uri = match notification {
        FileNotification::Open => {
            client.did_open(&opened, OUTSIDE_SOURCE);
            opened
        }
        FileNotification::Change => {
            client.did_change(&opened, 2, "fn h() -> u256 { 3 }\n");
            opened
        }
        FileNotification::WatchedCreated => {
            let uri = new_file("created.fe", "fn created() -> u256 { 4 }\n");
            client.file_event(&uri, FileChangeType::CREATED);
            uri
        }
        FileNotification::WatchedChanged => {
            std::fs::write(lib.to_file_path().unwrap(), "fn changed() -> u256 { 5 }\n").unwrap();
            client.file_changed(&lib);
            lib
        }
        FileNotification::WatchedDeleted => {
            std::fs::remove_file(lib.to_file_path().unwrap()).unwrap();
            client.file_event(&lib, FileChangeType::DELETED);
            lib
        }
        FileNotification::SavedManifest => {
            // Saving a manifest makes the server look for the files of its ingot.
            let uri = new_file("extra.fe", "fn extra() -> u256 { 6 }\n");
            client.did_save(&Url::from_file_path(root.join("lib/fe.toml")).unwrap());
            uri
        }
    };
    let symbols = client.document_symbols(&uri).await;
    occupied.await.unwrap().unwrap();
    client.shutdown().await;
    symbols
}

async fn assert_file_notifications_precede_later_requests<R>()
where
    R: request::Request<Params = u64, Result = ()> + Send + 'static,
{
    let mut failures = Vec::new();
    for notification in FileNotification::ALL {
        let (symbol, expected) = notification.symbol();
        if has_symbol(symbols_after::<R>(notification).await, symbol) != expected {
            failures.push(format!(
                "{notification:?}: the symbol `{symbol}` should be {}",
                if expected { "present" } else { "gone" }
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// While the server is busy, for example with the first check of a large
/// workspace, a notification and the requests behind it wait in line together.
/// The requests must see the effect of the notification.
#[tokio::test]
async fn mock_lsp_applies_file_notifications_before_later_requests_while_the_server_is_busy() {
    assert_file_notifications_precede_later_requests::<BusyActorRequest>().await;
}

/// A handler can hold the state of the server while it waits, as `initialized`
/// does while the client answers the registration of file watchers. The
/// notification then waits for it, and the requests behind the notification must
/// wait for the notification.
#[tokio::test]
async fn mock_lsp_applies_file_notifications_before_later_requests_while_a_handler_holds_the_state()
{
    assert_file_notifications_precede_later_requests::<HoldStateRequest>().await;
}

/// Issue #1946 reports `documentSymbol` and `inlayHint` failing for a file that
/// was just opened.
#[tokio::test]
async fn mock_lsp_answers_symbols_and_inlay_hints_right_after_did_open() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    write_workspace_with_outside_files(&root);
    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;

    let uri = Url::from_file_path(root.join("scratch/opened.fe")).unwrap();
    let occupied = occupy_server::<BusyActorRequest>(&client, 500).await;
    client.did_open(&uri, OUTSIDE_SOURCE);
    let (symbols, hints) = tokio::join!(
        client.server.clone().document_symbol(DocumentSymbolParams {
            text_document: text_document(&uri),
            partial_result_params: PartialResultParams::default(),
            work_done_progress_params: WorkDoneProgressParams::default(),
        }),
        client.server.clone().inlay_hint(InlayHintParams {
            work_done_progress_params: WorkDoneProgressParams::default(),
            text_document: text_document(&uri),
            range: Range::new(Position::new(0, 0), Position::new(4, 0)),
        }),
    );
    occupied.await.unwrap().unwrap();
    client.shutdown().await;

    assert!(
        has_symbol(symbols, "fn g"),
        "documentSymbol did not see the opened text"
    );
    assert!(
        matches!(&hints, Ok(Some(hints)) if !hints.is_empty()),
        "inlayHint did not see the opened text: {hints:?}"
    );
}

const STANDALONE_MESSAGE: &str = "This file is not part of an ingot";

/// A file outside every ingot is a valid way to work, so the note about it must
/// not be listed among the problems of the workspace. A file in an ingot gets no
/// such note.
#[tokio::test]
async fn mock_lsp_reports_files_outside_an_ingot_as_hints() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("lib/src")).unwrap();
    std::fs::create_dir_all(root.join("loose")).unwrap();
    std::fs::write(root.join("fe.toml"), "[workspace]\nmembers = [\"lib\"]\n").unwrap();
    std::fs::write(
        root.join("lib/fe.toml"),
        "[ingot]\nname = \"lib\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let member = Url::from_file_path(root.join("lib/src/lib.fe")).unwrap();
    let loose = Url::from_file_path(root.join("loose/a.fe")).unwrap();
    std::fs::write(member.to_file_path().unwrap(), "pub fn f() -> u256 { 1 }\n").unwrap();

    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;
    client.did_open(&member, "pub fn f() -> u256 { 1 }\n");
    client.did_open(&loose, "fn g() -> u256 { 2 }\n");
    assert!(client.wait_for_diagnostics(|d| d.uri == member).await);
    assert!(client.wait_for_diagnostics(|d| d.uri == loose).await);

    let notes = |uri: &Url| {
        client
            .diagnostics_for_uri(uri)
            .into_iter()
            .filter(|d| d.message.contains(STANDALONE_MESSAGE))
            .collect::<Vec<_>>()
    };
    let notes_on_loose_file = notes(&loose);
    assert_eq!(notes_on_loose_file.len(), 1, "{notes_on_loose_file:?}");
    assert_eq!(
        notes_on_loose_file[0].severity,
        Some(DiagnosticSeverity::HINT)
    );
    assert!(notes(&member).is_empty());
    client.shutdown().await;
}

// ---------------------------------------------------------------------------
// Documents that are not files
// ---------------------------------------------------------------------------

/// A document whose location has no file name, such as the root directory, is not
/// a file of the project. It used to be stored, and the next request that mapped
/// it to a module panicked, because a module takes its name from the file name.
/// Requests about it are answered like requests about any unknown document.
#[tokio::test]
async fn mock_lsp_answers_requests_about_a_document_without_a_file_name() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    write_workspace_with_outside_files(&root);
    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;

    let uri = Url::parse("file:///").unwrap();
    client.did_open(&uri, "fn f() {}\n");
    let answer = client.document_symbols(&uri).await;
    client.shutdown().await;
    assert!(
        matches!(
            &answer,
            Err(async_lsp::Error::Response(error)) if error.message.contains("File not found")
        ),
        "{answer:?}"
    );
}

#[tokio::test]
async fn standalone_generation_updates_diagnostics_and_hover_after_edits() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let uri = Url::from_file_path(root.join("derived.fe")).unwrap();
    let other_uri = Url::from_file_path(root.join("other.fe")).unwrap();

    let valid_source = r#"use core::derive::Derive
use core::meta::{Code, Expr, Item, Type, field, field_count}

pub trait Sum {
    fn sum(self) -> u256
}

pub struct SumDerive {}

impl Derive<trait Sum> for SumDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        var expr: Code<Expr> = quote { 0 }
        var i: usize = 0
        while i < field_count(ty) {
            let f = field(ty, i)
            expr = quote { ${expr} + self.${f} }
            i = i + 1
        }
        quote {
            fn sum(self) -> u256 {
                ${expr}
            }
        }
    }
}

pub struct Pair {
    pub a: u256,
    pub b: u256,
}

impl Sum for Pair with (SumDerive)

pub fn check(p: Pair) -> u256 {
    p.sum()
}
"#;
    let other_source = "pub fn helper(_ x: u256) -> u256 {\n    x + 1\n}\n\npub fn call_helper() -> u256 {\n    helper(1)\n}\n";
    let broken_source = valid_source.replace(
        "impl Sum for Pair with (SumDerive)",
        "impl Sum for Pair with (MissingProvider)",
    );
    let updated_source = valid_source.replace(
        "    pub b: u256,\n}",
        "    pub b: u256,\n    pub c: u256,\n}",
    );

    std::fs::write(uri.to_file_path().unwrap(), valid_source).unwrap();
    std::fs::write(other_uri.to_file_path().unwrap(), other_source).unwrap();

    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;

    client.clear_diagnostics();
    client.did_open(&other_uri, other_source);
    client.did_open(&uri, valid_source);

    assert!(
        client
            .wait_for_diagnostics(|d| {
                d.uri == uri
                    && !d
                        .diagnostics
                        .iter()
                        .any(|diag| diag.severity == Some(DiagnosticSeverity::ERROR))
            })
            .await,
        "expected no error diagnostics on valid standalone derive, got: {:?}",
        client.diagnostics_for_uri(&uri)
    );

    let sum_line = valid_source
        .lines()
        .position(|line| line.contains("p.sum()"))
        .unwrap() as u32;
    let sum_col = valid_source
        .lines()
        .nth(sum_line as usize)
        .unwrap()
        .find("sum")
        .unwrap() as u32;
    let hover = hover_at(&mut client, &uri, sum_line, sum_col).await;
    let text = hover_text(&hover);
    assert!(
        text.contains("Sum::sum"),
        "expected hover on generated method sum, got: {text}"
    );

    let other_hover = hover_at(&mut client, &other_uri, 5, 4).await;
    assert!(
        hover_text(&other_hover).contains("helper"),
        "expected unrelated standalone file hover to stay valid, got: {}",
        hover_text(&other_hover)
    );

    // Edit to a broken derive header and confirm an error diagnostic is published.
    client.clear_diagnostics();
    client.did_change(&uri, 2, &broken_source);
    assert!(
        client
            .wait_for_diagnostics(|d| {
                d.uri == uri
                    && d.diagnostics
                        .iter()
                        .any(|diag| diag.severity == Some(DiagnosticSeverity::ERROR))
            })
            .await,
        "expected error diagnostic after breaking provider, got: {:?}",
        client.diagnostics_for_uri(&uri)
    );

    // Fix the file with an updated struct layout and verify error clears and hover works.
    client.clear_diagnostics();
    client.did_change(&uri, 3, &updated_source);
    assert!(
        client
            .wait_for_diagnostics(|d| {
                d.uri == uri
                    && !d
                        .diagnostics
                        .iter()
                        .any(|diag| diag.severity == Some(DiagnosticSeverity::ERROR))
            })
            .await,
        "expected error diagnostics to clear after fixing derive, got: {:?}",
        client.diagnostics_for_uri(&uri)
    );

    let updated_sum_line = updated_source
        .lines()
        .position(|line| line.contains("p.sum()"))
        .unwrap() as u32;
    let updated_hover = hover_at(&mut client, &uri, updated_sum_line, sum_col).await;
    assert!(
        hover_text(&updated_hover).contains("sum"),
        "expected hover after edit recovery, got: {}",
        hover_text(&updated_hover)
    );

    // Verify a panic during generation preparation does not kill the server actor.
    crate::lsp_diagnostics::FORCE_PREPARATION_PANIC
        .store(true, std::sync::atomic::Ordering::SeqCst);
    client.clear_diagnostics();
    client.did_change(&uri, 4, valid_source);
    assert!(
        client.wait_for_diagnostics(|d| d.uri == uri).await,
        "server should stay alive after preparation panic"
    );
    assert!(
        !crate::lsp_diagnostics::FORCE_PREPARATION_PANIC.load(std::sync::atomic::Ordering::SeqCst),
        "FORCE_PREPARATION_PANIC latch was not consumed"
    );

    client.clear_diagnostics();
    client.did_change(&uri, 5, &updated_source);
    assert!(
        client
            .wait_for_diagnostics(|d| {
                d.uri == uri
                    && !d
                        .diagnostics
                        .iter()
                        .any(|diag| diag.severity == Some(DiagnosticSeverity::ERROR))
            })
            .await,
        "expected clean diagnostics after preparation panic recovery, got: {:?}",
        client.diagnostics_for_uri(&uri)
    );

    client.shutdown().await;
}

#[tokio::test]
async fn changing_one_request_replaces_only_its_provider_diagnostics() {
    shared_provider_diagnostics(false).await;
}

#[tokio::test]
async fn clients_share_all_errors_from_one_authored_provider_body() {
    shared_provider_diagnostics(true).await;
}

fn write_shared_provider_workspace(root: &Path, sources: [&str; 3]) -> [Url; 3] {
    std::fs::write(
        root.join("fe.toml"),
        "[workspace]\nmembers = [\"provider\", \"first\", \"second\"]\n",
    )
    .unwrap();
    let [provider, first, second] = sources;
    [("provider", provider), ("first", first), ("second", second)].map(|(name, source)| {
        let package = root.join(name);
        std::fs::create_dir_all(package.join("src")).unwrap();
        let mut manifest = format!("[ingot]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
        if name != "provider" {
            manifest.push_str("\n[dependencies]\nprovider = { path = \"../provider\" }\n");
        }
        std::fs::write(package.join("fe.toml"), manifest).unwrap();
        let file = package.join("src/lib.fe");
        std::fs::write(&file, source).unwrap();
        Url::from_file_path(file).unwrap()
    })
}

async fn shared_provider_diagnostics(shared_body: bool) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let provider_source = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}

pub trait First { fn first(self) -> u256 }
pub trait Second { fn second(self) -> bool }
pub struct FirstProvider {}
pub struct SecondProvider {}
impl Derive<trait First> for FirstProvider {
    const fn derive(_ ty: Type) -> Code<Item> {
        quote { fn first(self) -> u256 { true } }
    }
}
impl Derive<trait Second> for SecondProvider {
    const fn derive(_ ty: Type) -> Code<Item> {
        quote { fn second(self) -> bool { 42 } }
    }
}
"#;
    let provider_source = if shared_body {
        provider_source.replace(
            "        quote { fn first(self) -> u256 { true } }",
            "        let _first: u256 = true
        let _second: bool = 42
        quote { fn first(self) -> u256 { 0 } }",
        )
    } else {
        provider_source.to_owned()
    };
    let first_source = "use provider::{First, FirstProvider}\npub struct Subject {}\nimpl First for Subject with (FirstProvider)\n";
    let second_source = if shared_body {
        first_source
    } else {
        "use provider::{Second, SecondProvider}\npub struct Subject {}\nimpl Second for Subject with (SecondProvider)\n"
    };
    let uris =
        write_shared_provider_workspace(&root, [&provider_source, first_source, second_source]);
    let [provider_uri, first_uri, second_uri] = &uris;
    let first_line = provider_source
        .lines()
        .position(|line| line.contains(if shared_body { "_first:" } else { "{ true }" }))
        .unwrap() as u32;
    let second_line = provider_source
        .lines()
        .position(|line| line.contains(if shared_body { "_second:" } else { "{ 42 }" }))
        .unwrap() as u32;
    let provider_error_lines = |published: &PublishedDiagnostics| {
        published
            .diagnostics
            .iter()
            .filter(|diag| diag.severity == Some(DiagnosticSeverity::ERROR))
            .map(|diag| diag.range.start.line)
            .collect::<Vec<_>>()
    };
    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;
    client.did_open(first_uri, first_source);
    client.did_open(second_uri, second_source);
    assert!(
        client
            .wait_for_diagnostics(|published| {
                &published.uri == provider_uri
                    && provider_error_lines(published) == [first_line, second_line]
            })
            .await,
        "expected one error from each app, got {:?}",
        client.diagnostics_for_uri(provider_uri)
    );

    if shared_body {
        for (edited, leading_lines, positions) in [
            (None, "", [2, 2]),
            (Some(first_uri), "\n", [3, 2]),
            (Some(second_uri), "\n\n", [3, 4]),
        ] {
            if let Some(uri) = edited {
                client.clear_diagnostics();
                client.did_change(uri, 2, &format!("{leading_lines}{first_source}"));
            }
            for (requester, line) in [first_uri, second_uri].into_iter().zip(positions) {
                assert!(
                    client
                        .wait_for_diagnostics(|published| {
                            if &published.uri != requester {
                                return false;
                            }
                            let requests: Vec<_> = published
                                .diagnostics
                                .iter()
                                .filter(|diagnostic| {
                                    diagnostic.message == "derive requested here"
                                        && diagnostic.related_information.as_ref().is_some_and(
                                            |info| {
                                                info.iter().any(|related| {
                                                    &related.location.uri == provider_uri
                                                })
                                            },
                                        )
                                })
                                .map(|diagnostic| diagnostic.range.start.line)
                                .collect();
                            requests == [line, line]
                        })
                        .await,
                    "expected both shared errors to request {requester} on line {line}, got {:?}",
                    client.diagnostics_for_uri(requester)
                );
            }
        }
    }
    let removed_version = if shared_body { 3 } else { 2 };

    let remaining_after_first = if shared_body {
        vec![first_line, second_line]
    } else {
        vec![second_line]
    };
    client.clear_diagnostics();
    client.did_change(first_uri, removed_version, "pub struct Subject {}");
    assert!(
        client
            .wait_for_diagnostics(|published| {
                &published.uri == provider_uri
                    && provider_error_lines(published) == remaining_after_first
            })
            .await,
        "removing the first derive should leave the second error, got {:?}",
        client.diagnostics_for_uri(provider_uri)
    );

    let remaining_after_second = if shared_body {
        vec![first_line, second_line]
    } else {
        Vec::new()
    };
    client.clear_diagnostics();
    client.did_change(second_uri, removed_version, "pub struct Subject {}");
    assert!(
        client
            .wait_for_diagnostics(|published| {
                &published.uri == provider_uri
                    && provider_error_lines(published) == remaining_after_second
            })
            .await,
        "removing the remaining derive should clear the provider URI, got {:?}",
        client.diagnostics_for_uri(provider_uri)
    );
    client.shutdown().await;
}

#[tokio::test]
async fn shared_evaluation_reports_each_request_and_tracks_edits() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let provider = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}
pub trait Value { fn get() -> u256 }
pub struct Provider {}
impl Derive<trait Value> for Provider {
    const fn derive(_ ty: Type) -> Code<Item> {
        let number: u256 = 1 / 0
        quote { fn get() -> u256 { ${number} } }
    }
}
"#;
    let request = "use provider::{Value, Provider}\npub struct Subject {}\nimpl Value for Subject with (Provider)\n";
    let independent = "fn unrelated() -> u256 { false }\n";
    let first = format!("{request}{independent}");
    let removed_first = format!("pub struct Subject {{}}\n{independent}");
    let uris = write_shared_provider_workspace(&root, [provider, &first, request]);
    let [provider_uri, first_uri, second_uri] = &uris;
    let operation_line = provider
        .lines()
        .position(|line| line.contains("1 / 0"))
        .unwrap() as u32;
    let correct_publication = |published: &PublishedDiagnostics, expected: &[&Url]| {
        if &published.uri != provider_uri {
            return false;
        }
        let errors: Vec<_> = published
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Some(DiagnosticSeverity::ERROR))
            .collect();
        let mut requesters = Vec::new();
        for error in errors {
            if error.range.start.line != operation_line
                || !error.message.contains("division by zero")
            {
                return false;
            }
            let Some([related]) = error.related_information.as_deref() else {
                return false;
            };
            if related.location.range.start.line != 2 {
                return false;
            }
            requesters.push(&related.location.uri);
        }
        requesters.sort_unstable();
        requesters.as_slice() == expected
    };

    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;
    client.did_open(provider_uri, provider);
    client.did_open(first_uri, &first);
    client.did_open(second_uri, request);
    let both = [first_uri, second_uri];
    assert!(
        client
            .wait_for_diagnostics(|published| correct_publication(published, &both))
            .await,
        "expected distinct requests at the shared operation: {:?}",
        client.diagnostics_for_uri(provider_uri)
    );

    let repairs: [(&Url, i32, &str, &[&Url]); 4] = [
        (first_uri, 2, &removed_first, &[second_uri]),
        (first_uri, 3, &first, &both),
        (second_uri, 2, "pub struct Subject {}\n", &[first_uri]),
        (second_uri, 3, request, &both),
    ];
    for (uri, version, text, expected) in repairs {
        client.clear_diagnostics();
        client.did_change(uri, version, text);
        assert!(
            client
                .wait_for_diagnostics(|published| correct_publication(published, expected))
                .await,
            "editing {uri} should leave {expected:?}: {:?}",
            client.diagnostics_for_uri(provider_uri)
        );
    }

    client.clear_diagnostics();
    client.did_change(provider_uri, 2, &provider.replace("1 / 0", "1 / 1"));
    assert!(
        client
            .wait_for_diagnostics(|published| correct_publication(published, &[]))
            .await,
        "fixing the provider should clear both failures: {:?}",
        client.diagnostics_for_uri(provider_uri)
    );
    assert!(
        client
            .wait_for_diagnostics(|published| {
                &published.uri == first_uri
                    && published.diagnostics.iter().any(|diagnostic| {
                        diagnostic.code == Some(NumberOrString::String("8-0000".into()))
                    })
            })
            .await,
        "the independent authored error should remain: {:?}",
        client.diagnostics_for_uri(first_uri)
    );
    client.shutdown().await;
}

#[tokio::test]
async fn moving_a_shared_provider_keeps_the_request_of_each_application() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let provider = r#"use core::derive::Derive
use core::meta::{Code, Item, Type}
pub trait Value { fn get() -> u256 }
pub struct Provider {}
impl Derive<trait Value> for Provider {
    const fn derive(_ ty: Type) -> Code<Item> {
        let number: u256 = 1 / 0
        quote { fn get() -> u256 { ${number} } }
    }
}
"#;
    let request = "use provider::{Value, Provider}\npub struct Subject {}\nimpl Value for Subject with (Provider)\n";
    let uris = write_shared_provider_workspace(&root, [provider, request, request]);
    let [provider_uri, first_uri, second_uri] = &uris;
    let original_line = provider
        .lines()
        .position(|line| line.contains("1 / 0"))
        .unwrap() as u32;
    let published_at = |published: &PublishedDiagnostics, operation_line: u32| {
        if &published.uri != provider_uri {
            return false;
        }
        let mut requesters = Vec::new();
        for error in published
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Some(DiagnosticSeverity::ERROR))
        {
            let Some([related]) = error.related_information.as_deref() else {
                return false;
            };
            if error.range.start.line != operation_line || related.location.range.start.line != 2 {
                return false;
            }
            requesters.push(&related.location.uri);
        }
        requesters.sort_unstable();
        requesters == [first_uri, second_uri]
    };

    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;
    client.did_open(provider_uri, provider);
    client.did_open(first_uri, request);
    client.did_open(second_uri, request);
    assert!(
        client
            .wait_for_diagnostics(|published| published_at(published, original_line))
            .await,
        "expected both requests at the shared operation: {:?}",
        client.diagnostics_for_uri(provider_uri)
    );

    for (version, leading_lines, shift) in [(2, "\n\n", 2), (3, "\n", 1), (4, "", 0)] {
        client.clear_diagnostics();
        client.did_change(provider_uri, version, &format!("{leading_lines}{provider}"));
        assert!(
            client
                .wait_for_diagnostics(|published| published_at(published, original_line + shift))
                .await,
            "moving the provider by {shift} lines should keep both requests: {:?}",
            client.diagnostics_for_uri(provider_uri)
        );
    }
    client.shutdown().await;
}

#[tokio::test]
async fn package_generation_shares_one_view_for_diagnostics_hover_and_goto() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("provider/src")).unwrap();
    std::fs::create_dir_all(root.join("app/src")).unwrap();
    std::fs::write(
        root.join("fe.toml"),
        "[workspace]\nmembers = [\"provider\", \"app\"]\n",
    )
    .unwrap();
    std::fs::write(
        root.join("provider/fe.toml"),
        "[ingot]\nname = \"provider\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("app/fe.toml"),
        "[ingot]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nprovider = { path = \"../provider\" }\n",
    )
    .unwrap();

    let provider_source = r#"use core::derive::Derive
use core::meta::{Code, Expr, Item, Type, field, field_count}

pub trait Sum {
    fn sum(self) -> u256
}

pub struct SumDerive {}

impl Derive<trait Sum> for SumDerive {
    const fn derive(_ ty: Type) -> Code<Item> {
        var expr: Code<Expr> = quote { 0 }
        var i: usize = 0
        while i < field_count(ty) {
            let f = field(ty, i)
            expr = quote { ${expr} + self.${f} }
            i = i + 1
        }
        quote {
            fn sum(self) -> u256 {
                ${expr}
            }
        }
    }
}
"#;
    let app_source = r#"use provider::{Sum, SumDerive}

pub struct Pair {
    pub a: u256,
    pub b: u256,
}

impl Sum for Pair with (SumDerive)

pub fn check(p: Pair) -> u256 {
    p.sum()
}
"#;

    let provider_uri = Url::from_file_path(root.join("provider/src/lib.fe")).unwrap();
    let app_uri = Url::from_file_path(root.join("app/src/lib.fe")).unwrap();
    std::fs::write(provider_uri.to_file_path().unwrap(), provider_source).unwrap();
    std::fs::write(app_uri.to_file_path().unwrap(), app_source).unwrap();

    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;

    assert!(
        client
            .wait_for_diagnostics(|d| d.uri == app_uri && d.diagnostics.is_empty())
            .await,
        "expected clean diagnostics for derived package app, got: {:?}",
        client.diagnostics_for_uri(&app_uri)
    );

    let sum_line = app_source
        .lines()
        .position(|line| line.contains("p.sum()"))
        .unwrap() as u32;
    let sum_col = app_source
        .lines()
        .nth(sum_line as usize)
        .unwrap()
        .find("sum")
        .unwrap() as u32;
    let hover = hover_at(&mut client, &app_uri, sum_line, sum_col).await;
    assert!(
        hover_text(&hover).contains("sum"),
        "expected hover on package-derived method sum, got: {}",
        hover_text(&hover)
    );

    let provider_ref_line = app_source
        .lines()
        .position(|line| line.contains("impl Sum for Pair with (SumDerive)"))
        .unwrap() as u32;
    let provider_ref_col = app_source
        .lines()
        .nth(provider_ref_line as usize)
        .unwrap()
        .find("SumDerive")
        .unwrap() as u32;
    let goto = client
        .goto_definition(&app_uri, provider_ref_line, provider_ref_col)
        .await
        .expect("goto_definition failed")
        .expect("expected definition location for SumDerive");
    let target_uri = match goto {
        GotoDefinitionResponse::Scalar(loc) => loc.uri,
        GotoDefinitionResponse::Array(locs) => locs[0].uri.clone(),
        GotoDefinitionResponse::Link(links) => links[0].target_uri.clone(),
    };
    assert_eq!(target_uri, provider_uri);

    // Open provider before editing it so did_change updates the in-memory document.
    client.clear_diagnostics();
    client.did_open(&provider_uri, provider_source);
    assert!(
        client
            .wait_for_diagnostics(|d| d.uri == provider_uri && d.diagnostics.is_empty())
            .await,
        "expected clean diagnostics after opening provider, got: {:?}",
        client.diagnostics_for_uri(&provider_uri)
    );

    // 1. Wrong-signature edit (bool instead of u256) in the opened provider must
    //    surface a diagnostic on either provider or app, and changing back must clear both.
    client.clear_diagnostics();
    let wrong_signature_provider = provider_source.replace(
        "fn sum(self) -> u256 {\n                ${expr}\n            }",
        "fn sum(self) -> bool {\n                true\n            }",
    );
    client.did_change(&provider_uri, 2, &wrong_signature_provider);
    assert!(
        client
            .wait_for_diagnostics(|d| {
                (d.uri == provider_uri || d.uri == app_uri)
                    && d.diagnostics
                        .iter()
                        .any(|diag| diag.severity == Some(DiagnosticSeverity::ERROR))
            })
            .await,
        "expected wrong-signature diagnostic on provider or app after editing provider, got provider={:?}, app={:?}",
        client.diagnostics_for_uri(&provider_uri),
        client.diagnostics_for_uri(&app_uri)
    );

    client.clear_diagnostics();
    client.did_change(&provider_uri, 3, provider_source);
    assert!(
        client
            .wait_for_diagnostics(|d| {
                d.uri == provider_uri
                    && !d
                        .diagnostics
                        .iter()
                        .any(|diag| diag.severity == Some(DiagnosticSeverity::ERROR))
            })
            .await,
        "expected provider diagnostics to clear after restoring signature, got: {:?}",
        client.diagnostics_for_uri(&provider_uri)
    );
    assert!(
        client
            .wait_for_diagnostics(|d| {
                d.uri == app_uri
                    && !d
                        .diagnostics
                        .iter()
                        .any(|diag| diag.severity == Some(DiagnosticSeverity::ERROR))
            })
            .await,
        "expected app diagnostics to clear after restoring signature, got: {:?}",
        client.diagnostics_for_uri(&app_uri)
    );
    let repaired_hover = hover_at(&mut client, &app_uri, sum_line, sum_col).await;
    assert!(
        hover_text(&repaired_hover).contains("sum"),
        "expected hover after signature repair, got: {}",
        hover_text(&repaired_hover)
    );

    // 2. Omission edit (empty<Item>()) must surface a missing-method error on app,
    //    and restoring provider must clear app diagnostics again.
    client.clear_diagnostics();
    let omitted_method_provider = provider_source
        .replace(
            "use core::meta::{Code, Expr, Item, Type, field, field_count}",
            "use core::meta::{Code, Item, Type, empty}",
        )
        .replace(
            "        var expr: Code<Expr> = quote { 0 }\n        var i: usize = 0\n        while i < field_count(ty) {\n            let f = field(ty, i)\n            expr = quote { ${expr} + self.${f} }\n            i = i + 1\n        }\n        quote {\n            fn sum(self) -> u256 {\n                ${expr}\n            }\n        }",
            "        empty<Item>()",
        );
    client.did_change(&provider_uri, 4, &omitted_method_provider);
    assert!(
        client
            .wait_for_diagnostics(|d| {
                d.uri == app_uri
                    && d.diagnostics
                        .iter()
                        .any(|diag| diag.severity == Some(DiagnosticSeverity::ERROR))
            })
            .await,
        "expected dependent package diagnostics after omitting derived method, got: {:?}",
        client.diagnostics_for_uri(&app_uri)
    );

    client.clear_diagnostics();
    client.did_change(&provider_uri, 5, provider_source);
    assert!(
        client
            .wait_for_diagnostics(|d| {
                d.uri == app_uri
                    && !d
                        .diagnostics
                        .iter()
                        .any(|diag| diag.severity == Some(DiagnosticSeverity::ERROR))
            })
            .await,
        "expected app diagnostics to clear after restoring omitted method, got: {:?}",
        client.diagnostics_for_uri(&app_uri)
    );

    client.shutdown().await;
}

#[tokio::test]
async fn generated_module_edit() {
    const SOURCE: &str = include_str!("../../fe/tests/generated_modules_support/arithmetic.fe");
    const HEADER: &str = "pub mod numbers with (Arithmetic)\n";

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let uri = Url::from_file_path(root.join("arithmetic.fe")).unwrap();
    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;

    let removed = SOURCE.replace(HEADER, "");
    assert_ne!(removed, SOURCE);
    let restored = format!("\n\n{SOURCE}");
    let is_standalone_hint = |diagnostic: &Diagnostic| {
        diagnostic.severity == Some(DiagnosticSeverity::HINT)
            && diagnostic.code.is_none()
            && diagnostic.message.starts_with(STANDALONE_MESSAGE)
    };
    for (version, source, present) in [
        (1, SOURCE, true),
        (2, &removed, false),
        (3, &restored, true),
    ] {
        client.clear_diagnostics();
        if version == 1 {
            client.did_open(&uri, source);
        } else {
            client.did_change(&uri, version, source);
        }
        // The change schedules diagnostics through the real LSP notification path.
        client.wait_for_text(&uri, source).await;
        let matches_edit = |publication: &PublishedDiagnostics| {
            publication.uri == uri
                && (publication.diagnostics.iter().all(is_standalone_hint) == present)
        };
        assert!(
            client.wait_for_diagnostics(matches_edit).await,
            "version {version}: {:?}",
            client.diagnostics_for_uri(&uri)
        );
        let published = client.diagnostics();
        assert!(
            published.iter().all(|publication| publication.uri == uri),
            "version {version}: unrelated diagnostic publication: {published:?}"
        );
        let publication = published.into_iter().find(matches_edit).unwrap();
        let (hints, caller_diagnostics): (Vec<_>, Vec<_>) = publication
            .diagnostics
            .iter()
            .partition(|diagnostic| is_standalone_hint(diagnostic));
        assert_eq!(hints.len(), 1, "version {version}: {publication:?}");
        assert_eq!(hints[0].range, Range::default());
        assert_eq!(
            caller_diagnostics.len(),
            usize::from(!present),
            "version {version}: {publication:?}"
        );

        let position = |pattern: &str, name: &str| {
            let (line, text) = source
                .lines()
                .enumerate()
                .find(|(_, text)| text.contains(pattern))
                .unwrap();
            Position::new(
                line as u32,
                (text.find(pattern).unwrap() + pattern.find(name).unwrap()) as u32,
            )
        };
        if !present {
            let diagnostic = caller_diagnostics[0];
            assert_eq!(
                diagnostic.code,
                Some(NumberOrString::String("2-0002".into()))
            );
            let missing = "`numbers` is not found";
            assert_eq!(diagnostic.message, format!("{missing}\n{missing}"));
            let start = position("numbers::twice", "numbers");
            assert_eq!(
                diagnostic.range,
                Range::new(start, Position::new(start.line, start.character + 7)),
            );
        }

        for (name, declaration, reference) in [
            ("twice", "pub const fn twice", "numbers::twice"),
            ("LIMIT", "pub const LIMIT", "numbers::LIMIT"),
        ] {
            let at = position(reference, name);
            let definition = client
                .goto_definition(&uri, at.line, at.character + 1)
                .await
                .unwrap();
            if present {
                let start = position(declaration, name);
                let span = Range::new(
                    start,
                    Position::new(start.line, start.character + name.len() as u32),
                );
                match definition {
                    Some(GotoDefinitionResponse::Scalar(location)) => {
                        assert_eq!(location.uri, uri);
                        assert_eq!(location.range, span);
                    }
                    Some(GotoDefinitionResponse::Link(links)) if links.len() == 1 => {
                        assert_eq!(links[0].target_uri, uri);
                        assert_eq!(links[0].target_selection_range, span);
                    }
                    response => panic!("expected one definition for {name}, got {response:?}"),
                }
            } else {
                assert!(
                    definition.is_none(),
                    "stale definition for {name}: {definition:?}"
                );
            }
        }

        let at = position("numbers::twice", "twice");
        let completion = client
            .completion(&uri, at.line, at.character)
            .await
            .unwrap();
        let items = match completion {
            Some(CompletionResponse::Array(items)) => items,
            Some(CompletionResponse::List(list)) => list.items,
            None => Vec::new(),
        };
        for name in ["twice", "LIMIT"] {
            assert_eq!(
                items.iter().filter(|item| item.label == name).count(),
                usize::from(present),
                "version {version}: completions for {name}: {items:?}"
            );
        }
    }

    client.shutdown().await;
}

#[tokio::test]
async fn generated_module_type_fragment_error_points_to_its_writer() {
    const SOURCE: &str = include_str!("../../driver/tests/fixtures/module_fragment_origin.fe");

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let uri = Url::from_file_path(root.join("module_fragment_origin.fe")).unwrap();
    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;

    client.did_open(&uri, SOURCE);
    assert!(client.wait_for_diagnostic_code(&uri, "6-0003").await);
    let publication = client
        .diagnostics()
        .into_iter()
        .find(|publication| publication.uri == uri)
        .unwrap();
    let errors: Vec<_> = publication
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Some(DiagnosticSeverity::ERROR))
        .collect();
    let [error] = errors.as_slice() else {
        panic!("expected one fragment error: {publication:?}");
    };
    assert_eq!(error.code, Some(NumberOrString::String("6-0003".into())));
    assert_eq!(
        error.message,
        "trait bound is not satisfied\n`bool` doesn't implement `Name`"
    );
    let writer = Range::new(Position::new(6, 17), Position::new(6, 40));
    assert_eq!(error.range, writer);

    let requests: Vec<_> = publication
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.message == "module requested here")
        .collect();
    let [request] = requests.as_slice() else {
        panic!("expected one module request label: {publication:?}");
    };
    assert_eq!(
        request.range,
        Range::new(Position::new(21, 0), Position::new(21, 28))
    );
    let Some([related]) = request.related_information.as_deref() else {
        panic!("expected the request to link to the fragment writer: {request:?}");
    };
    assert_eq!(related.location.uri, uri);
    assert_eq!(related.location.range, writer);

    client.clear_diagnostics();
    let fixed = SOURCE.replace("type_of<bool>()", "type_of<u8>()");
    assert_ne!(fixed, SOURCE);
    client.did_change(&uri, 2, &fixed);
    client.wait_for_text(&uri, &fixed).await;
    assert!(
        client
            .wait_for_diagnostics(|publication| {
                publication.uri == uri
                    && matches!(
                        publication.diagnostics.as_slice(),
                        [hint] if hint.severity == Some(DiagnosticSeverity::HINT)
                            && hint.message.starts_with(STANDALONE_MESSAGE)
                    )
            })
            .await,
        "fragment diagnostics did not clear: {:?}",
        client.diagnostics_for_uri(&uri)
    );
    client.shutdown().await;
}

#[tokio::test]
async fn generated_packet_edit() {
    const PROVIDER: &str = r#"use core::meta::{Code, Generate, Item, ident_of}

pub struct Provider {}
impl Generate for Provider {
    const fn generate() -> Code<Item> {
        let p = ident_of([80, 97, 99, 107, 101, 116])
        let method = ident_of([114, 101, 97, 100])
        quote {
            pub struct ${p} { pub value: u256 }
            impl ${p} { pub const fn ${method}(self) -> u256 { self.value } }
        }
    }
}
"#;
    const HEADER: &str = "pub mod numbers with (Provider)";
    const CALLER: &str =
        "const fn answer() -> u256 { let p = numbers::Packet { value: 19 }\n p.read() }\n";

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let uri = Url::from_file_path(root.join("packet.fe")).unwrap();
    let mut client = MockLspClient::start().await;
    client
        .initialize_at(Url::from_directory_path(&root).unwrap())
        .await;

    let added = PROVIDER.replace("{ self.value }", "{ self.value + 1 }");
    let renamed = added.replace("[114, 101, 97, 100]", "[112, 101, 101, 107]");
    let updated = CALLER.replace("p.read()", "p.peek()");
    let moved = format!("{renamed}\n\n{HEADER}\n{updated}");
    let duplicated = renamed.replace(
        "pub struct ${p} { pub value: u256 }",
        "pub struct ${p} { pub value: u256 }\n            pub struct Packet { pub value: u256 }",
    );
    // The emitted impl still references Packet when both declarations exist.
    // Remove the external caller to isolate the conflict and that ambiguity.
    let revisions = [
        (
            format!("{PROVIDER}{HEADER}\n{CALLER}"),
            Some(("read", "read")),
            None,
        ),
        (
            format!("{added}{HEADER}\n{CALLER}"),
            Some(("read", "read")),
            None,
        ),
        (
            format!("{renamed}{HEADER}\n{CALLER}"),
            Some(("peek", "read")),
            Some("2-0010"),
        ),
        (
            format!("{renamed}{HEADER}\n{updated}"),
            Some(("peek", "peek")),
            None,
        ),
        (moved.clone(), Some(("peek", "peek")), None),
        (format!("{duplicated}\n\n{HEADER}\n"), None, Some("3-0100")),
        (format!("{duplicated}\n\n"), None, None),
        (moved, Some(("peek", "peek")), None),
    ];

    for (index, (source, expected_method, expected_code)) in revisions.into_iter().enumerate() {
        let version = i32::try_from(index + 1).unwrap();
        let span = |prefix: &str, token: &str| {
            let pattern = format!("{prefix}{token}");
            let (line, text) = source
                .lines()
                .enumerate()
                .find(|(_, text)| text.contains(&pattern))
                .unwrap_or_else(|| panic!("version {version}: missing {pattern:?}"));
            let start = (text.find(&pattern).unwrap() + prefix.len()) as u32;
            Range::new(
                Position::new(line as u32, start),
                Position::new(line as u32, start + token.len() as u32),
            )
        };
        client.clear_diagnostics();
        if index == 0 {
            client.did_open(&uri, &source);
        } else {
            client.did_change(&uri, version, &source);
        }
        client.wait_for_text(&uri, &source).await;
        let current = |publication: &PublishedDiagnostics| {
            publication.uri == uri
                && match expected_code {
                    Some(code) => publication.diagnostics.iter().any(|diagnostic| {
                        matches!(&diagnostic.code, Some(NumberOrString::String(actual)) if actual == code)
                    }),
                    None => matches!(
                        publication.diagnostics.as_slice(),
                        [hint] if hint.severity == Some(DiagnosticSeverity::HINT)
                            && hint.message.starts_with(STANDALONE_MESSAGE)
                    ),
                }
        };
        assert!(
            client.wait_for_diagnostics(current).await,
            "version {version}: {:?}",
            client.diagnostics_for_uri(&uri)
        );
        let publications = client.diagnostics();
        let publication = publications
            .iter()
            .find(|publication| current(publication))
            .unwrap();
        let errors: Vec<_> = publication
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Some(DiagnosticSeverity::ERROR))
            .collect();
        assert_eq!(
            errors.len(),
            usize::from(expected_code.is_some()) + usize::from(expected_code == Some("3-0100")),
            "version {version}: {publication:?}"
        );

        if expected_code == Some("2-0010") {
            let error = errors[0];
            assert!(
                error.message.starts_with("no method named `read`"),
                "{error:?}"
            );
            assert_eq!(error.range, span("p.", "read"));
        }
        if expected_code == Some("3-0100") {
            let find_error = |code: &str| {
                *errors.iter().find(|error| {
                matches!(&error.code, Some(NumberOrString::String(actual)) if actual == code)
            }).unwrap_or_else(|| panic!("missing {code}: {errors:?}"))
            };
            let ambiguity = find_error("2-0004");
            assert_eq!(ambiguity.range, span("impl ", "${p}"));
            let error = find_error("3-0100");
            assert_eq!(
                error.message,
                "conflicting definitions of `Packet`\n`Packet` is defined here"
            );
            assert_eq!(error.range, span("pub struct ", "${p}"));
            for (message, expected) in [
                ("`Packet` is redefined here", span("pub struct ", "Packet")),
                ("module requested here", span("", HEADER)),
            ] {
                let matching: Vec<_> = publication
                    .diagnostics
                    .iter()
                    .filter(|label| {
                        label.message == message
                            && label.related_information.as_ref().is_some_and(|links| {
                                links.iter().any(|link| link.location.range == error.range)
                            })
                    })
                    .collect();
                let [label] = matching.as_slice() else {
                    panic!("version {version}: expected {message}: {publication:?}");
                };
                assert_eq!(label.range, expected);
                let Some([related]) = label.related_information.as_deref() else {
                    panic!("version {version}: missing conflict link: {label:?}");
                };
                assert_eq!(related.location.uri, uri);
                assert_eq!(related.location.range, error.range);
            }
            assert_eq!(publication.diagnostics.len(), 8, "{publication:?}");
        }

        if expected_code == Some("3-0100") {
            continue;
        }
        let Some(DocumentSymbolResponse::Nested(symbols)) =
            client.document_symbols(&uri).await.unwrap()
        else {
            panic!("version {version}: expected document symbols");
        };
        for name in ["read", "peek", "Packet", "numbers"] {
            let expected = expected_method
                .is_some_and(|(method, _)| name == method || matches!(name, "Packet" | "numbers"));
            let matching: Vec<_> = symbols
                .iter()
                .filter(|symbol| symbol.name.split_whitespace().last() == Some(name))
                .collect();
            assert_eq!(
                matching.len(),
                usize::from(expected),
                "version {version}: {symbols:?}"
            );
            if expected && name == "numbers" {
                assert_eq!(matching[0].selection_range, span("pub mod ", "numbers"));
            }
        }

        let Some((method, call)) = expected_method else {
            continue;
        };
        let call = span("p.", call);
        let definition = client
            .goto_definition(&uri, call.start.line, call.start.character + 1)
            .await
            .unwrap();
        if expected_code.is_some() {
            assert!(
                definition.is_none(),
                "version {version}: stale definition {definition:?}"
            );
        } else {
            let expected = span("pub const fn ", "${method}");
            match definition {
                Some(GotoDefinitionResponse::Scalar(location)) => {
                    assert_eq!(location.uri, uri);
                    assert_eq!(location.range, expected);
                }
                Some(GotoDefinitionResponse::Link(links)) if links.len() == 1 => {
                    assert_eq!(links[0].target_uri, uri);
                    assert_eq!(links[0].target_selection_range, expected);
                }
                response => {
                    panic!("version {version}: expected one method definition: {response:?}")
                }
            }
        }
        let items = match client
            .completion(&uri, call.start.line, call.start.character)
            .await
            .unwrap()
        {
            Some(CompletionResponse::Array(items)) => items,
            Some(CompletionResponse::List(list)) => list.items,
            None => Vec::new(),
        };
        for name in ["read", "peek"] {
            assert_eq!(
                items.iter().filter(|item| item.label == name).count(),
                usize::from(name == method),
                "version {version}: completions for {name}: {items:?}"
            );
        }
    }
    client.shutdown().await;
}
