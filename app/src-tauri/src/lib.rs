//! The Varve desktop app.
//!
//! A binary crate calls [`run`] with its Tauri context (product name, bundle
//! id, frontend) and a list of extensions. The Varve binary in this crate
//! passes none; the extension API is how plugins add to the app.

// `CmdError` (varve-services) is large, and its shape is the contract with
// the UI: every variant serializes as it is. Clippy flags functions that
// return it only since it moved out of this crate; nothing here changed.
#![allow(clippy::result_large_err)]

pub mod glass;
mod ipc;
mod mcp_host;
mod menu;
pub mod permissions;
pub mod quit;
pub mod updates;

// The services live in `varve-services`, shared with the native apps; the
// modules keep their paths here so the shell and its tests read the same.
pub use varve_services::{
    DATA_DIR_ENV, SECRETS_ENV, StartError, activity_bridge, build_host, build_services, commands,
    device_id, drivers, ensure_crypto_provider, keychain_cleanup, m2, mcp, meta_get, meta_set,
    open_store, secret_store, secret_versions, sessions, settings, tunnels,
};

pub use crate::mcp_host::TauriHost;

use std::path::PathBuf;
use std::sync::Arc;

use serde::Serialize;
use tauri::Manager;
use varve_extension::{AppContext, Extension, ExtensionError, ExtensionHost, ExtensionInfo};

use crate::commands::Services;
use varve_store::StoreError;

/// Errors that stop the app from starting.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// An extension failed to register.
    #[error("extension failed to register: {0}")]
    Extension(#[from] ExtensionError),
    /// `app.db` could not be opened or migrated.
    #[error("local database error: {0}")]
    Store(#[from] StoreError),
    /// Tauri failed to start or run.
    #[error("window system error: {0}")]
    Tauri(#[from] tauri::Error),
    /// The data directory could not be found or created.
    #[error("data directory error: {0}")]
    DataDir(String),
}

impl From<StartError> for AppError {
    fn from(error: StartError) -> Self {
        match error {
            StartError::Extension(e) => Self::Extension(e),
            StartError::Store(e) => Self::Store(e),
            StartError::DataDir(e) => Self::DataDir(e),
        }
    }
}

/// State shared with every command.
pub(crate) struct AppState {
    pub(crate) ctx: AppContext,
    pub(crate) host: ExtensionHost,
}

/// What the UI needs to know about the running app.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AppInfo {
    version: &'static str,
    data_dir: String,
    extensions: Vec<ExtensionInfo>,
    capabilities: Vec<String>,
    commands: Vec<String>,
    /// A debug build (`tauri dev`): the webview's own menus and reload stay.
    debug_build: bool,
    /// The native glass behind the window; the UI is translucent only over it.
    glass: glass::Glass,
}

/// Directory that holds `app.db`.
pub(crate) struct DataDir(pub(crate) PathBuf);

/// The data directory: `<OS data dir>/Varve`.
///
/// It does not depend on the bundle id or the product name, so a renamed app
/// keeps reading the same `app.db` (design doc section 2.3). [`DATA_DIR_ENV`]
/// overrides it.
fn data_dir(app: &tauri::AppHandle) -> Result<PathBuf, AppError> {
    if let Some(dir) = std::env::var_os(DATA_DIR_ENV) {
        return Ok(PathBuf::from(dir));
    }
    let base = app
        .path()
        .data_dir()
        .map_err(|e| AppError::DataDir(e.to_string()))?;
    Ok(base.join("Varve"))
}

/// Starts the app.
///
/// # Errors
/// Returns an error when an extension fails to register, `app.db` cannot be
/// opened or migrated, or Tauri fails.
pub fn run(
    context: tauri::Context<tauri::Wry>,
    extensions: Vec<Box<dyn Extension>>,
) -> Result<(), AppError> {
    init_tracing();
    ensure_crypto_provider();
    let host = build_host(&extensions)?;
    tracing::info!(extensions = host.extensions().len(), "starting Varve");

    let builder = tauri::Builder::default();
    // One Varve per user: a second launch focuses the running window and
    // exits before it opens `app.db` (two processes would race on its
    // migrations and its locks). First among the plugins, so the second
    // instance stops before any other setup. A process started with its
    // own data folder (`VARVE_DATA_DIR`, development and tests) shares no
    // `app.db` with the installed app and may run beside it. `varve mcp`
    // never gets here (main.rs), so the bridge runs next to the app.
    let builder = if std::env::var_os(DATA_DIR_ENV).is_none() {
        builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            focus_main_window(app);
        }))
    } else {
        builder
    };
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init());
    // Windows and Linux update through the Tauri updater when the config
    // has a feed; macOS uses Sparkle (updates.rs).
    #[cfg(not(target_os = "macos"))]
    let builder = match updates::plugin(context.config()) {
        Some(plugin) => builder.plugin(plugin),
        None => builder,
    };
    builder
        .setup(move |app| {
            // The quit gate first: nothing later in setup may leave the app
            // without it.
            app.manage(quit::QuitGate::default());
            app.manage(updates::UpdateListener::default());
            // Before the menu: on macOS it offers "Check for Updates…" only
            // when Sparkle runs.
            updates::init(app.handle());
            #[cfg(target_os = "macos")]
            app.set_menu(quit::app_menu(app.handle())?)?;
            let dir = data_dir(app.handle())?;
            let store = Arc::new(open_store(&dir, &host)?);
            tracing::info!(path = %dir.display(), "app.db ready");
            let services = build_services(Arc::clone(&store), &dir, &host, secret_store())?;
            varve_services::record_app_started(&services, env!("CARGO_PKG_VERSION"));
            tauri::async_runtime::spawn(varve_services::run_retention(Arc::clone(&services)));
            tauri::async_runtime::spawn(varve_services::run_metadata_reaper(Arc::clone(&services)));
            // Off the main thread: a keychain prompt must not hold up the
            // window.
            services.retry_keychain_cleanup_in_background();
            app.manage(AppState {
                ctx: AppContext { store },
                host: host.clone(),
            });
            let mcp = Arc::new(mcp::McpController::new(
                Arc::clone(&services),
                Arc::new(TauriHost(app.handle().clone())),
                dir.clone(),
            ));
            {
                let mcp = Arc::clone(&mcp);
                tauri::async_runtime::spawn(async move {
                    mcp.start_from_settings().await;
                });
            }
            app.manage(mcp);
            app.manage(services);
            app.manage(DataDir(dir));
            let transparent = app
                .config()
                .app
                .windows
                .iter()
                .any(|window| window.label == "main" && window.transparent);
            let window_glass = app
                .get_webview_window("main")
                .map_or(glass::Glass::None, |window| {
                    glass::apply(&window, transparent)
                });
            app.manage(glass::WindowGlass(window_glass));
            Ok(())
        })
        .on_page_load(|webview, payload| {
            if payload.event() != tauri::webview::PageLoadEvent::Started
                || webview.label() != "main"
            {
                return;
            }
            // A (re)loading page has no quit handler yet, and does not
            // listen for Sparkle's relaunch question yet.
            if let Some(gate) = webview.try_state::<quit::QuitGate>() {
                gate.reset_ui();
            }
            if let Some(listener) = webview.try_state::<updates::UpdateListener>() {
                listener.set(false);
            }
            // Its tabs are gone: a new page begins (sessions opened from now
            // on are its own) and the old page's sessions are closed. The new
            // page reads what was closed with `reload_report`.
            if let Some(services) = webview.try_state::<Arc<Services>>() {
                let services = Arc::clone(&services);
                let unloaded = services.begin_page();
                if !unloaded.is_empty() {
                    tauri::async_runtime::spawn(async move {
                        let closed = services.close_unloaded_page(unloaded).await;
                        tracing::info!(closed, "closed the sessions of the previous page");
                    });
                }
            }
        })
        .invoke_handler(ipc::handler())
        .build(context)?
        .run(|app, event| {
            quit::on_run_event(app, &event);
            if matches!(event, tauri::RunEvent::Exit)
                && let Some(mcp) = app.try_state::<Arc<mcp::McpController>>()
            {
                mcp.forget_endpoint();
            }
        });
    Ok(())
}

/// Brings the main window to the front (a second launch of Varve).
fn focus_main_window(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    for (step, result) in [
        ("unminimize", window.unminimize()),
        ("show", window.show()),
        ("focus", window.set_focus()),
    ] {
        if let Err(error) = result {
            tracing::warn!(%error, step, "could not bring the window to the front");
        }
    }
}

fn init_tracing() {
    varve_services::init_tracing();
}
