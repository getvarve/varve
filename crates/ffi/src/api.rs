//! The methods the native apps call, as plain Rust: [`Core`] holds the
//! services, [`dispatch`] runs one method by name with a JSON request.
//!
//! Method names are the Tauri command names (`tree`, `create_folder`, ...)
//! and requests use the same camelCase argument names, so the Vue UI and the
//! native apps send the same JSON to the same code. Methods that only the
//! native apps need (the tree built in Rust) have names of their own.
//! [`METHODS`] lists every method; a test keeps it in step with the Tauri
//! commands.
//!
//! Answers are `{"ok": ...}` or `{"error": ...}`. An error is the services'
//! own [`CmdError`] as the Vue UI gets it (`{"kind": "invalid", "message":
//! ...}` and so on) with what to show for it under `presented` (`{"title",
//! "message", "code"?, "detail"?, "hint"?}`) and whether the session is gone
//! under `lostSession`, or a [`Failure`] of this crate.

// The services return their large `CmdError` as it is (its shape is the
// contract with every interface); `CallError` boxes it once it reaches this
// crate. The closures handed to `run_blocking` still return it unboxed.
#![allow(clippy::result_large_err)]

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use varve_extension::{ExtensionHost, ExtensionInfo};
use varve_secrets::{MemoryStore, SecretStore};
use varve_services::commands::{CmdError, Services, run_blocking};
use varve_services::connect_flow::TypedSecretVault;
use varve_services::connection_editor::ConnectFlows;
use varve_services::mcp::{McpHost, RECORDS_CHANGED_EVENT, SETTINGS_CHANGED_EVENT};
use varve_services::object_tree::browser::ObjectBrowser;
use varve_services::object_tree::overview::Overviews;
use varve_services::query_runs::QueryRuns;
use varve_services::workspace_tree::{build_tree, filter_tree};

/// An error of this crate, outside the services: `{"kind", "message"}`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Failure {
    /// `badRequest`, `unknownMethod`, `cancelled`, `notStarted`,
    /// `alreadyStarted`, `startFailed` or `internal`.
    pub kind: &'static str,
    /// What went wrong, in English.
    pub message: String,
}

impl Failure {
    /// A failure of `kind`.
    #[must_use]
    pub fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

/// What a method fails with: the services' error or one of this crate.
#[derive(Debug)]
pub enum CallError {
    /// The services refused or failed (boxed: `CmdError` is large).
    Services(Box<CmdError>),
    /// This crate refused or failed.
    Failure(Failure),
}

impl From<CmdError> for CallError {
    fn from(error: CmdError) -> Self {
        Self::Services(Box::new(error))
    }
}

impl From<Failure> for CallError {
    fn from(failure: Failure) -> Self {
        Self::Failure(failure)
    }
}

impl CallError {
    fn to_json(&self) -> Value {
        let encoded = match self {
            // With the words every interface shows for it (`presented`), and
            // whether the session is gone (`lostSession`): the interface
            // forgets it, so the next call opens a new one.
            Self::Services(error) => serde_json::to_value(error.as_ref()).and_then(|mut value| {
                value["presented"] =
                    serde_json::to_value(varve_services::present::present_error(error))?;
                value["lostSession"] =
                    Value::Bool(varve_services::query_runs::is_lost_session(error));
                Ok(value)
            }),
            Self::Failure(failure) => serde_json::to_value(failure),
        };
        encoded.unwrap_or_else(|e| json!({ "kind": "internal", "message": e.to_string() }))
    }
}

/// The answer text of a finished call.
#[must_use]
pub fn answer(result: Result<Value, CallError>) -> String {
    match result {
        Ok(value) => json!({ "ok": value }),
        Err(error) => json!({ "error": error.to_json() }),
    }
    .to_string()
}

/// An error answer for a problem outside any method.
#[must_use]
pub fn failure_answer(kind: &'static str, message: &str) -> String {
    answer(Err(Failure::new(kind, message).into()))
}

/// Where events go: one handler, set by the app, that gets
/// `{"event": name, "payload": ...}` as text. Events sent while no handler
/// is set are dropped (nothing is listening).
#[derive(Default)]
pub struct Events {
    handler: Mutex<Option<EventHandler>>,
}

/// Gets each event as text.
pub type EventHandler = Box<dyn Fn(&str) + Send + Sync>;

impl Events {
    /// Sets the handler, replacing any earlier one; `None` removes it.
    pub fn set(&self, handler: Option<EventHandler>) {
        if let Ok(mut slot) = self.handler.lock() {
            *slot = handler;
        }
    }

    /// Sends `payload` as event `name`.
    pub fn emit(&self, name: &str, payload: impl Serialize) {
        let text = match serde_json::to_value(payload) {
            Ok(payload) => json!({ "event": name, "payload": payload }).to_string(),
            Err(error) => {
                tracing::warn!(%error, event = name, "could not encode an event");
                return;
            }
        };
        if let Ok(slot) = self.handler.lock()
            && let Some(handler) = slot.as_ref()
        {
            handler(&text);
        }
    }
}

/// The [`McpHost`] of the native apps: changes made by MCP tools become
/// events. The update setting belongs to the app's updater (Sparkle), which
/// this crate does not reach yet, so it reports "does not update itself".
pub struct EventHost(pub Arc<Events>);

#[async_trait]
impl McpHost for EventHost {
    fn records_changed(&self) {
        self.0.emit(RECORDS_CHANGED_EVENT, ());
    }

    fn settings_changed(&self) {
        self.0.emit(SETTINGS_CHANGED_EVENT, ());
    }

    async fn update_auto_check(&self) -> Result<Option<bool>, CmdError> {
        Ok(None)
    }

    async fn set_update_auto_check(&self, _auto_check: bool) -> Result<(), CmdError> {
        Err(CmdError::Invalid {
            message: "This build does not update itself.".into(),
        })
    }
}

/// How the app starts the core (`varve_init`).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartConfig {
    /// The app's version, for `app.started` and `app_info`.
    pub app_version: String,
    /// The data directory; left out, [`varve_services::data_dir`] decides
    /// (`VARVE_DATA_DIR`, else `~/Library/Application Support/Varve`).
    #[serde(default)]
    pub data_dir: Option<PathBuf>,
    /// Keep secrets in memory only, as `VARVE_SECRETS=memory` does.
    #[serde(default)]
    pub memory_secrets: bool,
}

/// The running core: the services, the runtime they run on, and the calls
/// that can still be cancelled.
pub struct Core {
    /// The services every method calls.
    pub services: Arc<Services>,
    /// The extension host (no extensions in the native apps yet).
    pub host: ExtensionHost,
    /// The data directory in use.
    pub data_dir: PathBuf,
    /// The app's version.
    pub app_version: String,
    /// Where events go.
    pub events: Arc<Events>,
    /// Secrets typed without "Save in keychain", for this app run only.
    pub vault: Arc<TypedSecretVault>,
    /// Connects waiting for the user to answer a prompt.
    pub flows: ConnectFlows,
    /// Query runs kept for copy, export and the value panel.
    pub runs: QueryRuns,
    /// The object trees of the sidebar.
    pub objects: ObjectBrowser,
    /// The listings of the open overviews.
    pub overviews: Overviews,
    runtime: tokio::runtime::Runtime,
    calls: Mutex<HashMap<u64, CancellationToken>>,
    next_call: AtomicU64,
}

impl Core {
    /// Opens `app.db`, builds the services and starts their background
    /// tasks (activity retention, idle metadata sessions, keychain cleanup).
    ///
    /// # Errors
    /// The runtime, the data directory or `app.db` failed.
    pub fn start(config: StartConfig, events: Arc<Events>) -> Result<Self, Failure> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("varve-core")
            .build()
            .map_err(|e| Failure::new("startFailed", format!("no runtime: {e}")))?;
        let start = |e: varve_services::StartError| Failure::new("startFailed", e.to_string());
        let host = varve_services::build_host(&[])
            .map_err(|e| Failure::new("startFailed", e.to_string()))?;
        let data_dir = match config.data_dir {
            Some(dir) => dir,
            None => varve_services::data_dir().map_err(start)?,
        };
        let store = Arc::new(varve_services::open_store(&data_dir, &host).map_err(start)?);
        let secrets = if config.memory_secrets {
            Arc::new(MemoryStore::default()) as Arc<dyn SecretStore>
        } else {
            varve_services::secret_store()
        };
        // Building the services spawns nothing, but the sessions' drivers
        // expect a runtime around them.
        let services = {
            let _guard = runtime.enter();
            varve_services::build_services(Arc::clone(&store), &data_dir, &host, secrets)
                .map_err(start)?
        };
        varve_services::record_app_started(&services, &config.app_version);
        runtime.spawn(varve_services::run_retention(Arc::clone(&services)));
        runtime.spawn(varve_services::run_metadata_reaper(Arc::clone(&services)));
        services.retry_keychain_cleanup_in_background();
        let objects = ObjectBrowser::with_listener({
            let events = Arc::clone(&events);
            Box::new(move |connection_id| {
                events.emit(
                    crate::objects::OBJECTS_CHANGED_EVENT,
                    json!({ "connectionId": connection_id }),
                );
            })
        });
        tracing::info!(path = %data_dir.display(), "Varve core started");
        Ok(Self {
            services,
            host,
            data_dir,
            app_version: config.app_version,
            events,
            vault: Arc::new(TypedSecretVault::default()),
            flows: ConnectFlows::default(),
            runs: QueryRuns::default(),
            objects,
            overviews: Overviews::default(),
            runtime,
            calls: Mutex::new(HashMap::new()),
            next_call: AtomicU64::new(1),
        })
    }

    /// Starts `method` on the runtime and returns its call id at once;
    /// `done` gets the answer text from a runtime thread. A call cancelled
    /// with [`Self::cancel`] answers with the error kind `cancelled`.
    pub fn spawn_call(
        self: &Arc<Self>,
        method: String,
        request: String,
        done: impl FnOnce(String) + Send + 'static,
    ) -> u64 {
        let id = self.next_call.fetch_add(1, Ordering::Relaxed);
        let token = CancellationToken::new();
        if let Ok(mut calls) = self.calls.lock() {
            calls.insert(id, token.clone());
        }
        let core = Arc::clone(self);
        self.runtime.spawn(async move {
            let result = tokio::select! {
                result = run_method(&core, &method, &request) => result,
                () = token.cancelled() => Err(Failure::new("cancelled", "The call was cancelled.").into()),
            };
            if let Ok(mut calls) = core.calls.lock() {
                calls.remove(&id);
            }
            done(answer(result));
        });
        id
    }

    /// Runs `method` and waits for its answer text (tests, and callers
    /// that are already off the main thread).
    pub fn call_blocking(self: &Arc<Self>, method: &str, request: &str) -> String {
        let core = Arc::clone(self);
        answer(self.runtime.block_on(run_method(&core, method, request)))
    }

    /// Cancels call `id`. Unknown or finished calls are ignored. The
    /// method's future is dropped; a running query is not stopped on the
    /// server by this (the app calls `cancel` with the session for that).
    pub fn cancel(&self, id: u64) {
        if let Ok(calls) = self.calls.lock()
            && let Some(token) = calls.get(&id)
        {
            token.cancel();
        }
    }

    /// Forgets cached secrets and TLS keys, as the Tauri app does on quit.
    pub fn shutdown(&self) {
        self.services.secret_cache.forget_all();
        varve_driver::tls_key::forget_cached_keys();
    }
}

/// Every method of [`dispatch`], by name.
pub const METHODS: &[&str] = &[
    "app_info",
    "tree",
    "sessions",
    "create_folder",
    "workspace_tree",
    "display_info",
    "connection_form_new",
    "connection_form_load",
    "connection_form_check",
    "connection_form_switch_engine",
    "connection_form_save",
    "connection_form_test",
    "connect_start",
    "connect_answer",
    "connect_cancel",
    "update_folder",
    "move_folder",
    "folder_contents",
    "delete_folder",
    "move_connection",
    "duplicate_connection",
    "delete_connection",
    "forget_secret",
    "close_session",
    "busy_sessions",
    "query_run",
    "query_cancel",
    "query_forget",
    "query_copy",
    "query_cell",
    "query_export",
    "query_history",
    "saved_query_check",
    "saved_query_save",
    "delete_query",
    "sql_highlight",
    "sql_complete",
    "objects_browse",
    "objects_attach",
    "objects_expand",
    "objects_refresh",
    "objects_retry",
    "objects_session_cancelled",
    "objects_disconnect",
    "objects_session_gone",
    "objects_set_include_system",
    "objects_state",
    "sidebar_items",
    "sidebar_collapse_plan",
    "object_copy_text",
    "overview_prepare",
    "overview_list",
    "overview_view",
    "overview_forget",
];

/// What `app_info` answers: the Tauri app's `AppInfo` without its window
/// glass, which belongs to the Tauri window.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    version: String,
    data_dir: String,
    extensions: Vec<ExtensionInfo>,
    capabilities: Vec<String>,
    commands: Vec<String>,
    debug_build: bool,
}

/// Request of `workspace_tree`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorkspaceTreeRequest {
    /// Keep only nodes matching this text, with their ancestors.
    #[serde(default)]
    filter: Option<String>,
}

/// Request of `create_folder`, as the Tauri command takes it.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateFolderRequest {
    #[serde(default)]
    parent_id: Option<String>,
    name: String,
    #[serde(default)]
    color: Option<String>,
}

/// An empty request: `{}` or `null`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArguments {}

/// Decodes a request that has fields of its own (no default).
pub(crate) fn decode_required<T: DeserializeOwned>(request: &str) -> Result<T, CallError> {
    serde_json::from_str(request.trim())
        .map_err(|e| Failure::new("badRequest", e.to_string()).into())
}

fn decode<T: DeserializeOwned + Default>(request: &str) -> Result<T, CallError> {
    let trimmed = request.trim();
    if trimmed.is_empty() || trimmed == "null" {
        return Ok(T::default());
    }
    serde_json::from_str(trimmed).map_err(|e| Failure::new("badRequest", e.to_string()).into())
}

pub(crate) fn encode(value: impl Serialize) -> Result<Value, CallError> {
    serde_json::to_value(value).map_err(|e| Failure::new("internal", e.to_string()).into())
}

pub(crate) async fn blocking<T, F>(core: &Arc<Core>, work: F) -> Result<Value, CallError>
where
    T: Serialize + Send + 'static,
    F: FnOnce(&Services) -> Result<T, CmdError> + Send + 'static,
{
    let services = Arc::clone(&core.services);
    encode(run_blocking(move || work(&services)).await?)
}

fn run_method<'a>(
    core: &'a Arc<Core>,
    method: &'a str,
    request: &'a str,
) -> impl Future<Output = Result<Value, CallError>> + Send + 'a {
    dispatch(core, method, request)
}

/// Runs one method. Never panics on bad input: every problem is an error.
///
/// # Errors
/// The method is unknown, its request does not decode, or it failed.
pub async fn dispatch(core: &Arc<Core>, method: &str, request: &str) -> Result<Value, CallError> {
    match method {
        "app_info" => {
            let NoArguments {} = decode(request)?;
            encode(AppInfo {
                version: core.app_version.clone(),
                data_dir: core.data_dir.display().to_string(),
                extensions: core.host.extensions().to_vec(),
                capabilities: core.host.capabilities(),
                commands: core.host.command_names(),
                debug_build: cfg!(debug_assertions),
            })
        }
        "tree" => {
            let NoArguments {} = decode(request)?;
            blocking(core, Services::tree).await
        }
        "create_folder" => {
            let CreateFolderRequest {
                parent_id,
                name,
                color,
            } = decode(request)?;
            blocking(core, move |services| {
                services.create_folder(parent_id.as_deref(), &name, color.as_deref())
            })
            .await
        }
        "sessions" => {
            let NoArguments {} = decode(request)?;
            encode(core.services.sessions())
        }
        "workspace_tree" => {
            let WorkspaceTreeRequest { filter } = decode(request)?;
            blocking(core, move |services| {
                let tree = build_tree(&services.tree()?);
                Ok(match filter {
                    Some(text) => filter_tree(&tree, &text),
                    None => tree,
                })
            })
            .await
        }
        // Only in this crate's tests: a call that ends only when cancelled.
        #[cfg(test)]
        "__test_wait_forever" => {
            std::future::pending::<()>().await;
            Ok(Value::Null)
        }
        "display_info" => {
            let NoArguments {} = decode(request)?;
            encode(json!({
                "engines": varve_services::display::engines(),
                "environments": varve_services::display::environments(),
                "tlsModes": varve_services::display::tls_modes(),
            }))
        }
        other => {
            if let Some(result) = crate::connections::dispatch(core, other, request).await {
                return result;
            }
            if let Some(result) = crate::queries::dispatch(core, other, request).await {
                return result;
            }
            if let Some(result) = crate::objects::dispatch(core, other, request).await {
                return result;
            }
            match crate::sql_syntax::dispatch(other, request) {
                Some(result) => result,
                None => Err(Failure::new("unknownMethod", format!("no method {other:?}")).into()),
            }
        }
    }
}
