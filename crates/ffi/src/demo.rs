//! Demo records for screenshots, the Swift fixtures and trying the native
//! app: folders, connections to the databases of `dev/docker-compose.yml`
//! and a saved query. No secrets are stored; connecting asks for the
//! password (`varve_dev`).

// `CmdError` is the services' own error type and is not boxed there; this
// development helper returns it as is, like the app's command layer does.
#![allow(clippy::result_large_err)]

use serde_json::json;
use varve_records::{ConnectionInput, SavedQueryInput};
use varve_services::commands::{CmdError, Services};

/// Fills an empty workspace with the demo records.
///
/// # Errors
/// The services refused a record (a bug in this list) or storage failed.
pub fn seed(services: &Services) -> Result<(), CmdError> {
    let local = services.create_folder(None, "Local development", None)?;
    let webshop = services.create_folder(None, "Webshop", Some("blue"))?;
    let reporting = services.create_folder(Some(&webshop.id), "Reporting", None)?;

    let connection = |folder: Option<&str>,
                      name: &str,
                      engine: &str,
                      port: u16,
                      database: Option<&str>,
                      username: Option<&str>,
                      environment: &str|
     -> Result<ConnectionInput, CmdError> {
        serde_json::from_value(json!({
            "folderId": folder,
            "name": name,
            "engine": engine,
            "host": "localhost",
            "port": port,
            "database": database,
            "username": username,
            "environment": environment,
        }))
        .map_err(|e| CmdError::Internal {
            message: e.to_string(),
        })
    };

    let pg18 = services.create_connection(&connection(
        Some(&local.id),
        "PostgreSQL 18",
        "postgres",
        54318,
        Some("postgres"),
        Some("varve"),
        "development",
    )?)?;
    services.create_connection(&connection(
        Some(&local.id),
        "MySQL 8.4",
        "mysql",
        33084,
        None,
        Some("root"),
        "development",
    )?)?;
    services.create_connection(&connection(
        Some(&local.id),
        "Redis 7.4",
        "redis",
        63074,
        None,
        None,
        "development",
    )?)?;
    services.create_connection(&connection(
        Some(&webshop.id),
        "Orders",
        "postgres",
        54318,
        Some("postgres"),
        Some("varve"),
        "production",
    )?)?;
    services.create_connection(&connection(
        Some(&webshop.id),
        "Orders staging",
        "postgres",
        54318,
        Some("postgres"),
        Some("varve"),
        "staging",
    )?)?;
    services.create_connection(&connection(
        Some(&reporting.id),
        "Warehouse",
        "mariadb",
        33114,
        None,
        Some("root"),
        "test",
    )?)?;
    services.create_connection(&connection(
        None,
        "Sessions cache",
        "redis",
        63180,
        None,
        None,
        "staging",
    )?)?;
    services.create_query(&SavedQueryInput {
        folder_id: None,
        connection_id: Some(pg18.id),
        database: Some("postgres".into()),
        name: "Largest tables".into(),
        sql: "SELECT relname, pg_total_relation_size(oid) AS bytes\n\
              FROM pg_class WHERE relkind = 'r'\n\
              ORDER BY bytes DESC LIMIT 20;"
            .into(),
        tags: Vec::new(),
    })?;
    services.create_query(&SavedQueryInput {
        folder_id: Some(webshop.id),
        connection_id: None,
        database: None,
        name: "Open orders".into(),
        sql: "SELECT * FROM orders WHERE status = 'open';".into(),
        tags: Vec::new(),
    })?;
    Ok(())
}
