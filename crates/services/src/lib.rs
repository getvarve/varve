//! Everything the Varve interfaces call, without any window code.
//!
//! [`commands::Services`] holds the records, sessions, catalogs, plans and
//! live panels; [`build_services`] makes one. The Tauri app (`varve-app`)
//! and the native apps (through `varve-ffi`) are thin shells around it, so
//! every interface runs the same code. Events that reach an interface go
//! through traits it implements ([`m2::notify::NotifyEmitter`],
//! [`m2::pubsub::PubSubEmitter`], [`mcp::McpHost`]).

pub mod activity_bridge;
pub mod commands;
pub mod connect_flow;
pub mod connection_editor;
pub mod connection_form;
pub mod display;
pub mod keychain_cleanup;
pub mod m2;
pub mod mcp;
pub mod object_tree;
pub mod present;
pub mod query_runs;
pub mod query_view;
pub mod secret_versions;
pub mod sessions;
pub mod settings;
pub mod sql_syntax;
pub mod tunnels;
pub mod workspace_tree;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use varve_activity::{Recorder, RecorderSettings};
use varve_driver::Driver;
use varve_extension::{AppContext, Extension, ExtensionError, ExtensionHost, HostBuilder};
use varve_records::Records;
use varve_secrets::{KeychainStore, MemoryStore, SecretCache, SecretStore};
use varve_store::{MigrationSet, Store, StoreError, core_migrations};

use crate::activity_bridge::ActivityBridge;
use crate::commands::Services;
use crate::sessions::{SessionEvent, SessionManager};
use crate::tunnels::Tunnels;

/// Environment variable that overrides the data directory, for development
/// and tests.
pub const DATA_DIR_ENV: &str = "VARVE_DATA_DIR";

/// Environment variable that selects the secret store: `memory` keeps
/// secrets in process memory only (development and automated tests on
/// machines without a keychain). Anything else uses the OS keychain.
pub const SECRETS_ENV: &str = "VARVE_SECRETS";

/// Errors that stop the services from starting.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    /// An extension failed to register.
    #[error("extension failed to register: {0}")]
    Extension(#[from] ExtensionError),
    /// `app.db` could not be opened or migrated.
    #[error("local database error: {0}")]
    Store(#[from] StoreError),
    /// The data directory could not be found or created.
    #[error("data directory error: {0}")]
    DataDir(String),
}

/// Registers the extensions and returns the host. Runs before any window
/// opens, so a broken extension stops the app with a clear error.
///
/// # Errors
/// Returns the first registration error.
pub fn build_host(extensions: &[Box<dyn Extension>]) -> Result<ExtensionHost, ExtensionError> {
    let mut builder = HostBuilder::new();
    for extension in extensions {
        builder.add(extension.as_ref())?;
    }
    Ok(builder.build())
}

/// Opens `app.db` in `dir` and applies core and extension migrations.
///
/// # Errors
/// Returns an error when the directory cannot be created or a migration fails.
pub fn open_store(dir: &Path, host: &ExtensionHost) -> Result<Store, StartError> {
    std::fs::create_dir_all(dir)
        .map_err(|e| StartError::DataDir(format!("{}: {e}", dir.display())))?;
    let store = Store::open(&dir.join("app.db"))?;
    let mut sets: Vec<MigrationSet> = vec![core_migrations()];
    sets.extend(host.migration_sets().iter().cloned());
    store.migrate(&sets)?;
    Ok(store)
}

/// The data directory: [`DATA_DIR_ENV`] when set, else `Varve` in the OS
/// data directory (`~/Library/Application Support/Varve` on macOS).
///
/// It does not depend on the bundle id or the product name, so a renamed
/// app keeps reading the same `app.db` (design doc section 2.3).
///
/// # Errors
/// The OS has no data directory for this user.
pub fn data_dir() -> Result<PathBuf, StartError> {
    if let Some(dir) = std::env::var_os(DATA_DIR_ENV) {
        return Ok(PathBuf::from(dir));
    }
    dirs::data_dir()
        .map(|base| base.join("Varve"))
        .ok_or_else(|| StartError::DataDir("this user has no data directory".to_string()))
}

/// Reads a value from `core_meta`.
///
/// # Errors
/// Storage errors.
pub fn meta_get(store: &Store, key: &str) -> Result<Option<String>, StoreError> {
    store.with_conn(|c| {
        let mut stmt = c.prepare("SELECT value FROM core_meta WHERE key = ?1")?;
        let mut rows = stmt.query([key])?;
        Ok(match rows.next()? {
            Some(row) => Some(row.get(0)?),
            None => None,
        })
    })
}

/// Writes a value to `core_meta`.
///
/// # Errors
/// Storage errors.
pub fn meta_set(store: &Store, key: &str, value: &str) -> Result<(), StoreError> {
    store.with_conn(|c| {
        c.execute(
            "INSERT INTO core_meta (key, value) VALUES (?1, ?2) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    })
}

/// The id of this device, created on first start.
///
/// # Errors
/// Storage errors.
pub fn device_id(store: &Store) -> Result<String, StoreError> {
    if let Some(id) = meta_get(store, "device_id")? {
        return Ok(id);
    }
    let id = uuid::Uuid::now_v7().to_string();
    store.with_conn(|c| {
        c.execute(
            "INSERT OR IGNORE INTO core_meta (key, value) VALUES ('device_id', ?1)",
            [&id],
        )?;
        Ok(())
    })?;
    Ok(meta_get(store, "device_id")?.unwrap_or(id))
}

/// The database drivers of Varve.
#[must_use]
pub fn drivers() -> Vec<Arc<dyn Driver>> {
    vec![
        Arc::new(varve_driver_postgres::PostgresDriver::new()),
        Arc::new(varve_driver_mysql::MysqlDriver::new()),
        Arc::new(varve_driver_redis::RedisDriver::new()),
    ]
}
/// Builds every service the commands use.
///
/// # Errors
/// Storage errors.
pub fn build_services(
    store: Arc<Store>,
    dir: &Path,
    host: &ExtensionHost,
    secrets: Arc<dyn SecretStore>,
) -> Result<Arc<Services>, StartError> {
    let device = device_id(&store)?;
    let recorder = Arc::new(Recorder::new(
        Arc::clone(&store),
        RecorderSettings {
            actor_id: varve_activity::LOCAL_ACTOR.to_string(),
            device_id: device.clone(),
            text_level: settings::load(&store)?.text_level,
        },
    ));
    let ctx = AppContext {
        store: Arc::clone(&store),
    };

    // Activity events reach extensions through the on_activity hook.
    let hook_host = host.clone();
    let hook_ctx = ctx.clone();
    recorder.on_recorded(move |event| {
        hook_host.emit_activity(
            &hook_ctx,
            &varve_extension::ActivityEvent {
                action: event.action.clone(),
                details: event.details.clone(),
            },
        );
    });

    let records = Records::new(Arc::clone(&store));
    let bridge = ActivityBridge::new(Arc::clone(&recorder), records.clone());
    let connect_host = host.clone();
    let connect_ctx = ctx;
    let catalogs = Arc::new(m2::CatalogCache::default());
    let sink_catalogs = Arc::clone(&catalogs);
    let m2_state = Arc::new(m2::M2State::new(Arc::clone(&store)));
    let sink_m2 = Arc::clone(&m2_state);
    let sink: crate::sessions::EventSink = Arc::new(move |event: SessionEvent| {
        if let SessionEvent::Closed { info, .. } = &event {
            sink_catalogs.forget(&info.id);
            sink_m2.plans.forget_session(&info.id);
            // B2: stop the tab's LISTEN / NOTIFY listener.
            sink_m2.notify.forget_session(&info.id);
            // B1: close the tab's Redis Pub/Sub subscriptions.
            sink_m2.pubsub.forget_session(&info.id);
            // B1: stop the tab's background key digest reads.
            sink_m2.digests.forget_session(&info.id);
            // Stop the tab's bulk TTL jobs and memory analyses.
            sink_m2.bulk_ttl.forget_session(&info.id);
            sink_m2.memory_runs.forget_session(&info.id);
        }
        if let SessionEvent::Opened { info, .. } = &event {
            connect_host.emit_connect(
                &connect_ctx,
                &varve_extension::ConnectEvent {
                    connection_id: info.connection_id.clone(),
                    engine: info.engine,
                },
            );
        }
        bridge.handle(&event);
    });
    let sessions = Arc::new(SessionManager::new(drivers(), sink));
    let tunnels = Tunnels::new(dir.join("known_hosts"), device, Arc::clone(&recorder));
    // Every keychain read goes through the cache (design: one keychain
    // access per secret per app run, shared by all sessions of a profile).
    let secret_cache = Arc::new(SecretCache::new(
        secrets,
        settings::load_secrets(&store)?.remember_for_session,
    ));
    let services = Arc::new(Services {
        store,
        records,
        secrets: Arc::clone(&secret_cache) as Arc<dyn SecretStore>,
        secret_cache,
        sessions,
        tunnels,
        activity: recorder,
        catalogs,
        metadata: Arc::new(m2::metadata::MetadataPool::default()),
        m2: m2_state,
        keychain_cleanup: keychain_cleanup::BackgroundCleanup::default(),
    });
    services.migrate_shared_secret_versions();
    Ok(services)
}

/// Closes object browser metadata sessions that were not used for
/// [`m2::metadata::METADATA_IDLE`], checking once a minute. Runs until the
/// task is dropped; the shell spawns it on its runtime.
pub async fn run_metadata_reaper(services: Arc<Services>) {
    let mut minute = tokio::time::interval(std::time::Duration::from_secs(60));
    loop {
        minute.tick().await;
        let closed = services
            .close_idle_metadata(m2::metadata::METADATA_IDLE)
            .await;
        if closed > 0 {
            tracing::debug!(closed, "closed idle metadata sessions");
        }
    }
}

/// Applies the stored retention period now and then once a day while the
/// app runs (design doc 9.5). Runs until the task is dropped; the shell
/// spawns it on its runtime.
pub async fn run_retention(services: Arc<Services>) {
    let mut daily = tokio::time::interval(std::time::Duration::from_secs(24 * 60 * 60));
    loop {
        daily.tick().await;
        // A large prune holds `app.db` for a while: on the blocking pool,
        // not on an async worker.
        let services = Arc::clone(&services);
        if let Err(error) = commands::run_blocking(move || services.apply_stored_retention()).await
        {
            tracing::warn!(%error, "could not apply the activity retention period");
        }
    }
}

/// Records `app.started` with the version of the running app.
pub fn record_app_started(services: &Services, version: &str) {
    if let Err(error) = varve_activity::ActivityEvent::app_started(version)
        .build()
        .map_err(|e| e.to_string())
        .and_then(|event| services.activity.record(event).map_err(|e| e.to_string()))
    {
        tracing::warn!(%error, "could not record app.started");
    }
}

/// The secret store selected by [`SECRETS_ENV`].
#[must_use]
pub fn secret_store() -> Arc<dyn SecretStore> {
    if std::env::var(SECRETS_ENV).is_ok_and(|v| v == "memory") {
        tracing::warn!("secrets are kept in memory only ({SECRETS_ENV}=memory)");
        Arc::new(MemoryStore::default())
    } else {
        Arc::new(KeychainStore)
    }
}

/// Installs the rustls `ring` provider unless the process already chose one.
///
/// On Windows and Linux tauri-plugin-updater builds reqwest with rustls but
/// without a provider, and building a `reqwest::Client` then panics. Call
/// this before building one: the app does at start (for the updater), and
/// [`mcp::http_client`] does for the `varve mcp` bridge.
pub fn ensure_crypto_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // Fails only when another thread installed a provider first, which
        // is just as good.
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

/// Logs to stderr, filtered by `VARVE_LOG` (default `info`). A second call
/// (for example in tests) keeps the first subscriber.
pub fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_env("VARVE_LOG")
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_host_store_migrates() -> Result<(), Box<dyn std::error::Error>> {
        let host = build_host(&[])?;
        assert!(host.extensions().is_empty());
        let dir = std::env::temp_dir().join(format!("varve-services-test-{}", std::process::id()));
        let store = open_store(&dir, &host)?;
        let tables: i64 = store.with_conn(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'core_meta'",
                [],
                |r| r.get(0),
            )?)
        })?;
        assert_eq!(tables, 1);
        drop(store);
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
