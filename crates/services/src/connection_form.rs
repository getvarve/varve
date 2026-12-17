//! The connection editor's form, shared by every interface: the fields as
//! the user types them, the rules (the same as `validate_connection` in
//! `varve_records`, with its messages, but every broken field at once), the
//! conversion to a [`ConnectionInput`] and the typed secrets, and the key
//! that says when a test result no longer applies.
//!
//! Port of `packages/ui/src/lib/connectionSchema.ts`; the Tauri UI keeps its
//! own copy until it is retired.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use varve_core::Engine;
use varve_driver::TlsMode;
use varve_records::{
    ConnectionInput, ConnectionOptions, ConnectionProfile, Environment, SshAuthMethod, SshSettings,
    TlsSettings,
};

const MAX_NAME: usize = 200;
const MAX_HOST: usize = 255;
const MAX_TIMEOUT_MS: u64 = 86_400_000;
const MAX_INIT_SQL_BYTES: usize = 65_536;
/// Highest Redis logical database number a profile stores (`u16`); the
/// server's own `databases` setting may allow fewer.
const MAX_REDIS_DB: u64 = 65_535;

/// The editor's fields. Numbers are text, as typed; empty means "not set".
/// The secrets are never filled from a stored profile.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectionForm {
    /// Name.
    pub name: String,
    /// Folder id, empty for the top level.
    pub folder_id: String,
    /// Color token, empty for none.
    pub color: String,
    /// Engine.
    pub engine: Engine,
    /// Host.
    pub host: String,
    /// Port, empty for the engine's default.
    pub port: String,
    /// Database (schema for MySQL and MariaDB).
    pub database: String,
    /// User.
    pub username: String,
    /// Environment.
    pub environment: Environment,
    /// The database password typed in the form.
    pub password: String,
    /// Save the typed password in the keychain.
    pub save_password: bool,
    /// TLS.
    pub tls: TlsForm,
    /// SSH tunnel.
    pub ssh: SshForm,
    /// Options.
    pub options: OptionsForm,
}

/// The TLS fields.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TlsForm {
    /// Mode.
    pub mode: TlsMode,
    /// CA file.
    pub ca_path: String,
    /// Client certificate file.
    pub client_cert_path: String,
    /// Client key file.
    pub client_key_path: String,
    /// Passphrase of an encrypted client key, typed in the form.
    pub passphrase: String,
    /// Save the typed passphrase in the keychain.
    pub save_passphrase: bool,
}

/// The SSH tunnel fields.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SshForm {
    /// Tunnel on.
    pub enabled: bool,
    /// SSH host.
    pub host: String,
    /// SSH port.
    pub port: String,
    /// SSH user.
    pub username: String,
    /// How the tunnel signs in.
    pub auth: SshAuthMethod,
    /// Private key file.
    pub key_path: String,
    /// SSH password or key passphrase, typed in the form.
    pub secret: String,
    /// Save the typed SSH secret in the keychain.
    pub save_secret: bool,
}

/// The option fields.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OptionsForm {
    /// Read-only sessions.
    pub read_only: bool,
    /// Ask before destructive statements.
    pub confirm_destructive: bool,
    /// Statement timeout in milliseconds.
    pub statement_timeout_ms: String,
    /// TCP keepalive interval in seconds.
    pub keepalive_s: String,
    /// Statements run on every connect.
    pub init_sql: String,
    /// Show system schemas and objects.
    pub show_system_objects: bool,
    /// Redis logical database number.
    pub redis_db: String,
}

impl std::fmt::Debug for ConnectionForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The typed secrets never reach a log.
        f.debug_struct("ConnectionForm")
            .field("name", &self.name)
            .field("engine", &self.engine)
            .field("host", &self.host)
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for TlsForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsForm")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for SshForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshForm")
            .field("enabled", &self.enabled)
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for OptionsForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OptionsForm").finish_non_exhaustive()
    }
}

/// A broken rule: the field's path (`name`, `tls.clientKeyPath`) and the
/// message to show at it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FormIssue {
    /// Field path, as in the form's JSON keys joined with dots.
    pub field: &'static str,
    /// User-facing message.
    pub message: String,
}

/// What the editor submits: the profile input and the secrets typed in the form.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnectionSubmit {
    /// The profile input, normalized as the server does.
    pub input: ConnectionInput,
    /// The typed database password.
    pub password: Option<String>,
    /// Save it in the keychain.
    pub save_password: bool,
    /// The typed SSH secret (only while the tunnel signs in with one).
    pub ssh_secret: Option<String>,
    /// Save it in the keychain.
    pub save_ssh_secret: bool,
    /// The typed TLS key passphrase (only with a client key and TLS on).
    pub tls_passphrase: Option<String>,
    /// Save it in the keychain.
    pub save_tls_passphrase: bool,
}

impl std::fmt::Debug for ConnectionSubmit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionSubmit")
            .field("input", &self.input)
            .field("password", &self.password.as_ref().map(|_| "[redacted]"))
            .field(
                "ssh_secret",
                &self.ssh_secret.as_ref().map(|_| "[redacted]"),
            )
            .field(
                "tls_passphrase",
                &self.tls_passphrase.as_ref().map(|_| "[redacted]"),
            )
            .finish_non_exhaustive()
    }
}

fn is_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit())
}

/// `value` is a whole number from `min` to `max` (digits only, no sign).
fn in_range(value: &str, min: u64, max: u64) -> bool {
    is_digits(value) && value.parse::<u64>().is_ok_and(|n| (min..=max).contains(&n))
}

fn is_color_token(color: &str) -> bool {
    color.len() <= 32
        && color
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Every broken rule of `form`, in field order. Empty when it can be saved.
#[must_use]
pub fn validate_form(form: &ConnectionForm) -> Vec<FormIssue> {
    let mut issues = Vec::new();
    let mut issue = |field: &'static str, message: &str| {
        issues.push(FormIssue {
            field,
            message: message.to_owned(),
        });
    };

    let name = form.name.trim();
    if name.is_empty() {
        issue("name", "A connection needs a name.");
    } else if name.chars().count() > MAX_NAME {
        issue("name", "Connection names can be at most 200 characters.");
    }

    let color = form.color.trim();
    if !color.is_empty() && !is_color_token(color) {
        issue(
            "color",
            "Colors are lowercase tokens such as `violet` or `red-500`.",
        );
    }

    let host = form.host.trim();
    if host.is_empty() {
        issue("host", "Enter the host name or IP address.");
    } else if host.len() > MAX_HOST || host.chars().any(char::is_whitespace) {
        issue(
            "host",
            "The host name cannot contain spaces and can be at most 255 characters.",
        );
    }
    let port = form.port.trim();
    if !port.is_empty() && !in_range(port, 1, 65_535) {
        issue("port", "The port must be between 1 and 65535.");
    }
    if form.engine == Engine::Redis && !form.database.trim().is_empty() {
        issue(
            "database",
            "Redis has no database name; choose the logical database number instead.",
        );
    }

    let cert = !form.tls.client_cert_path.trim().is_empty();
    let key = !form.tls.client_key_path.trim().is_empty();
    let pair = "A client certificate needs its key, and a key needs its certificate.";
    if cert && !key {
        issue("tls.clientKeyPath", pair);
    }
    if key && !cert {
        issue("tls.clientCertPath", pair);
    }
    if form.tls.mode == TlsMode::Disable && (!form.tls.ca_path.trim().is_empty() || cert) {
        issue(
            "tls.mode",
            "TLS is disabled, so remove the certificate files or pick another TLS mode.",
        );
    }

    if form.ssh.enabled {
        let ssh_host = form.ssh.host.trim();
        if ssh_host.is_empty() || ssh_host.chars().any(char::is_whitespace) {
            issue("ssh.host", "Enter the SSH host.");
        }
        if !in_range(form.ssh.port.trim(), 1, 65_535) {
            issue("ssh.port", "The SSH port must be between 1 and 65535.");
        }
        if form.ssh.username.trim().is_empty() {
            issue("ssh.username", "Enter the SSH user.");
        }
        if form.ssh.auth == SshAuthMethod::KeyFile && form.ssh.key_path.trim().is_empty() {
            issue("ssh.keyPath", "Choose the SSH private key file.");
        }
    }

    let timeout = form.options.statement_timeout_ms.trim();
    if !timeout.is_empty() && !in_range(timeout, 1, MAX_TIMEOUT_MS) {
        issue(
            "options.statementTimeoutMs",
            "The statement timeout must be between 1 ms and 24 hours.",
        );
    }
    let keepalive = form.options.keepalive_s.trim();
    if !keepalive.is_empty() && !in_range(keepalive, 0, u64::from(u32::MAX)) {
        issue(
            "options.keepaliveS",
            "The keepalive interval is a whole number of seconds.",
        );
    }
    if form.options.init_sql.len() > MAX_INIT_SQL_BYTES {
        issue("options.initSql", "Init SQL can be at most 64 KB.");
    }
    let db = form.options.redis_db.trim();
    if form.engine == Engine::Redis {
        if !in_range(db, 0, MAX_REDIS_DB) {
            issue(
                "options.redisDb",
                "The Redis database number is a whole number from 0 to 65535 (a default server has 0 to 15).",
            );
        }
    } else if !db.is_empty() && db != "0" {
        issue(
            "options.redisDb",
            "A Redis database number only applies to Redis connections.",
        );
    }
    issues
}

/// The text fields whose emptiness a rule can refuse, so an interface can
/// mark the ones that are required right now.
pub const TEXT_FIELDS: [&str; 16] = [
    "name",
    "color",
    "host",
    "port",
    "database",
    "username",
    "tls.caPath",
    "tls.clientCertPath",
    "tls.clientKeyPath",
    "ssh.host",
    "ssh.port",
    "ssh.username",
    "ssh.keyPath",
    "options.statementTimeoutMs",
    "options.keepaliveS",
    "options.redisDb",
];

fn text_field_mut<'a>(form: &'a mut ConnectionForm, field: &str) -> Option<&'a mut String> {
    Some(match field {
        "name" => &mut form.name,
        "color" => &mut form.color,
        "host" => &mut form.host,
        "port" => &mut form.port,
        "database" => &mut form.database,
        "username" => &mut form.username,
        "tls.caPath" => &mut form.tls.ca_path,
        "tls.clientCertPath" => &mut form.tls.client_cert_path,
        "tls.clientKeyPath" => &mut form.tls.client_key_path,
        "ssh.host" => &mut form.ssh.host,
        "ssh.port" => &mut form.ssh.port,
        "ssh.username" => &mut form.ssh.username,
        "ssh.keyPath" => &mut form.ssh.key_path,
        "options.statementTimeoutMs" => &mut form.options.statement_timeout_ms,
        "options.keepaliveS" => &mut form.options.keepalive_s,
        "options.redisDb" => &mut form.options.redis_db,
        _ => return None,
    })
}

/// The fields of [`TEXT_FIELDS`] that a rule refuses when left empty with
/// the rest of `form` as it is (a key file only while the tunnel signs in
/// with one, a client key only next to a certificate).
#[must_use]
pub fn required_fields(form: &ConnectionForm) -> Vec<&'static str> {
    TEXT_FIELDS
        .into_iter()
        .filter(|&field| {
            let mut cleared = form.clone();
            if let Some(text) = text_field_mut(&mut cleared, field) {
                text.clear();
            }
            validate_form(&cleared)
                .iter()
                .any(|issue| issue.field == field)
        })
        .collect()
}

fn opt_text(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn opt_number<T: std::str::FromStr>(value: &str) -> Option<T> {
    value.trim().parse().ok()
}

/// Converts a form without issues into the backend input (the same
/// normalization the server applies) and the typed secrets.
#[must_use]
pub fn to_submit(form: &ConnectionForm) -> ConnectionSubmit {
    let engine = form.engine;
    let ssh_port = form.ssh.port.trim();
    let input = ConnectionInput {
        folder_id: (!form.folder_id.is_empty()).then(|| form.folder_id.clone()),
        name: form.name.trim().to_owned(),
        color: opt_text(&form.color),
        engine,
        host: form.host.trim().to_owned(),
        port: opt_number(&form.port),
        database: if engine == Engine::Redis {
            None
        } else {
            opt_text(&form.database)
        },
        username: opt_text(&form.username),
        environment: form.environment,
        tls: TlsSettings {
            mode: form.tls.mode,
            ca_path: opt_text(&form.tls.ca_path),
            client_cert_path: opt_text(&form.tls.client_cert_path),
            client_key_path: opt_text(&form.tls.client_key_path),
        },
        ssh: SshSettings {
            enabled: form.ssh.enabled,
            host: form.ssh.host.trim().to_owned(),
            // Validated only while the tunnel is on: a port left behind in
            // the switched off tunnel is kept when valid, else the default.
            port: if in_range(ssh_port, 1, 65_535) {
                opt_number(ssh_port).unwrap_or(22)
            } else {
                22
            },
            username: form.ssh.username.trim().to_owned(),
            auth: form.ssh.auth,
            key_path: opt_text(&form.ssh.key_path),
        },
        options: ConnectionOptions {
            read_only: form.options.read_only,
            confirm_destructive: form.environment == Environment::Production
                || form.options.confirm_destructive,
            statement_timeout_ms: opt_number(&form.options.statement_timeout_ms),
            keepalive_s: opt_number(&form.options.keepalive_s),
            init_sql: opt_text(&form.options.init_sql),
            show_system_objects: form.options.show_system_objects,
            redis_db: if engine == Engine::Redis {
                opt_number(&form.options.redis_db).unwrap_or(0)
            } else {
                0
            },
        },
    };
    let ssh_uses_secret = form.ssh.enabled && form.ssh.auth != SshAuthMethod::Agent;
    let uses_client_key =
        form.tls.mode != TlsMode::Disable && !form.tls.client_key_path.trim().is_empty();
    let typed = |value: &str, used: bool| (used && !value.is_empty()).then(|| value.to_owned());
    ConnectionSubmit {
        input,
        password: typed(&form.password, true),
        save_password: form.save_password,
        ssh_secret: typed(&form.ssh.secret, ssh_uses_secret),
        save_ssh_secret: form.ssh.save_secret,
        tls_passphrase: typed(&form.tls.passphrase, uses_client_key),
        save_tls_passphrase: form.tls.save_passphrase,
    }
}

/// What a connection test depends on: everything that decides how and
/// where it connects, and the secrets typed for it, as a SHA-256 digest (so
/// the key carries no secret). Name, color, folder and the settings that
/// only steer the app (environment, destructive confirmation, system
/// objects) are left out, so changing them keeps a test result.
#[must_use]
pub fn test_key(submit: &ConnectionSubmit) -> String {
    let input = &submit.input;
    let key = serde_json::json!({
        "engine": input.engine,
        "host": input.host,
        "port": input.port,
        "database": input.database,
        "username": input.username,
        "tls": input.tls,
        "ssh": input.ssh,
        "options": {
            "readOnly": input.options.read_only,
            "statementTimeoutMs": input.options.statement_timeout_ms,
            "keepaliveS": input.options.keepalive_s,
            "initSql": input.options.init_sql,
            "redisDb": input.options.redis_db,
        },
        "password": submit.password,
        "sshSecret": submit.ssh_secret,
        "tlsPassphrase": submit.tls_passphrase,
    });
    let digest = Sha256::digest(key.to_string().as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Form values for a new connection.
#[must_use]
pub fn empty_form(engine: Engine, folder_id: Option<&str>) -> ConnectionForm {
    ConnectionForm {
        name: String::new(),
        folder_id: folder_id.unwrap_or_default().to_owned(),
        color: String::new(),
        engine,
        host: "localhost".to_owned(),
        port: String::new(),
        database: String::new(),
        username: String::new(),
        environment: Environment::Development,
        password: String::new(),
        save_password: true,
        tls: TlsForm {
            mode: TlsMode::Prefer,
            ca_path: String::new(),
            client_cert_path: String::new(),
            client_key_path: String::new(),
            passphrase: String::new(),
            save_passphrase: true,
        },
        ssh: SshForm {
            enabled: false,
            host: String::new(),
            port: "22".to_owned(),
            username: String::new(),
            auth: SshAuthMethod::Password,
            key_path: String::new(),
            secret: String::new(),
            save_secret: true,
        },
        options: OptionsForm {
            read_only: false,
            confirm_destructive: true,
            statement_timeout_ms: String::new(),
            keepalive_s: String::new(),
            init_sql: String::new(),
            show_system_objects: false,
            redis_db: "0".to_owned(),
        },
    }
}

/// The form after the user picks `engine`: a port left at the old
/// engine's default goes back to empty (the new engine's default), Redis
/// has no database name, and the other engines have no Redis database
/// number.
#[must_use]
pub fn switch_engine(form: &ConnectionForm, engine: Engine) -> ConnectionForm {
    let mut next = form.clone();
    if form.engine == engine {
        return next;
    }
    if form.port.trim() == varve_records::default_port(form.engine).to_string() {
        next.port = String::new();
    }
    if engine == Engine::Redis {
        next.database = String::new();
    } else {
        next.options.redis_db = "0".to_owned();
    }
    next.engine = engine;
    next
}

/// Form values that edit a saved profile. Secrets are never loaded; the
/// profile's `savedSecrets` says which ones the keychain holds.
#[must_use]
pub fn form_from_profile(profile: &ConnectionProfile) -> ConnectionForm {
    let number = |n: Option<u64>| n.map(|n| n.to_string()).unwrap_or_default();
    ConnectionForm {
        name: profile.name.clone(),
        folder_id: profile.folder_id.clone().unwrap_or_default(),
        color: profile.color.clone().unwrap_or_default(),
        engine: profile.engine,
        host: profile.host.clone(),
        port: profile.port.to_string(),
        database: profile.database.clone().unwrap_or_default(),
        username: profile.username.clone().unwrap_or_default(),
        environment: profile.environment,
        password: String::new(),
        save_password: true,
        tls: TlsForm {
            mode: profile.tls.mode,
            ca_path: profile.tls.ca_path.clone().unwrap_or_default(),
            client_cert_path: profile.tls.client_cert_path.clone().unwrap_or_default(),
            client_key_path: profile.tls.client_key_path.clone().unwrap_or_default(),
            passphrase: String::new(),
            save_passphrase: true,
        },
        ssh: SshForm {
            enabled: profile.ssh.enabled,
            host: profile.ssh.host.clone(),
            port: profile.ssh.port.to_string(),
            username: profile.ssh.username.clone(),
            auth: profile.ssh.auth,
            key_path: profile.ssh.key_path.clone().unwrap_or_default(),
            secret: String::new(),
            save_secret: true,
        },
        options: OptionsForm {
            read_only: profile.options.read_only,
            confirm_destructive: profile.options.confirm_destructive,
            statement_timeout_ms: number(profile.options.statement_timeout_ms),
            keepalive_s: number(profile.options.keepalive_s.map(u64::from)),
            init_sql: profile.options.init_sql.clone().unwrap_or_default(),
            show_system_objects: profile.options.show_system_objects,
            redis_db: profile.options.redis_db.to_string(),
        },
    }
}

/// The form field a server `invalid` message belongs to, or `None` for a
/// message about the whole form.
#[must_use]
pub fn field_for_server_message(message: &str) -> Option<&'static str> {
    let has = |part: &str| message.contains(part);
    let starts = |part: &str| message.starts_with(part);
    Some(if has("needs a name") || has("names can be at most") {
        "name"
    } else if starts("Colors are") {
        "color"
    } else if has("host name or IP") || has("host name cannot") {
        "host"
    } else if starts("The port must") {
        "port"
    } else if has("Redis has no database name") {
        "database"
    } else if has("client certificate needs its key") {
        "tls.clientCertPath"
    } else if has("TLS is disabled") {
        "tls.mode"
    } else if has("SSH host") {
        "ssh.host"
    } else if has("SSH port") {
        "ssh.port"
    } else if has("SSH user") {
        "ssh.username"
    } else if has("SSH private key") {
        "ssh.keyPath"
    } else if has("statement timeout") {
        "options.statementTimeoutMs"
    } else if has("Init SQL") || starts("Init command on line") {
        "options.initSql"
    } else if has("Redis database number") {
        "options.redisDb"
    } else {
        return None;
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn valid() -> ConnectionForm {
        ConnectionForm {
            name: "Orders".into(),
            host: "db.internal".into(),
            ..empty_form(Engine::Postgres, None)
        }
    }

    fn errors(form: &ConnectionForm) -> BTreeMap<&'static str, String> {
        validate_form(form)
            .into_iter()
            .map(|issue| (issue.field, issue.message))
            .collect()
    }

    #[test]
    fn accepts_a_minimal_valid_connection() {
        assert!(errors(&valid()).is_empty());
    }

    #[test]
    fn requires_a_name_and_a_host_with_the_server_messages() {
        let form = ConnectionForm {
            name: "  ".into(),
            host: String::new(),
            ..valid()
        };
        let found = errors(&form);
        assert_eq!(found["name"], "A connection needs a name.");
        assert_eq!(found["host"], "Enter the host name or IP address.");
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn rejects_long_names_spaces_in_hosts_and_bad_ports() {
        let form = ConnectionForm {
            name: "x".repeat(201),
            host: "db internal".into(),
            port: "70000".into(),
            ..valid()
        };
        assert_eq!(
            errors(&form).into_keys().collect::<Vec<_>>(),
            ["host", "name", "port"]
        );
        let zero = ConnectionForm {
            port: "0".into(),
            ..valid()
        };
        assert_eq!(
            errors(&zero)["port"],
            "The port must be between 1 and 65535."
        );
        let ok = ConnectionForm {
            port: "5432".into(),
            ..valid()
        };
        assert!(errors(&ok).is_empty());
    }

    #[test]
    fn rejects_a_database_name_for_redis_and_checks_the_redis_database_number() {
        let redis = ConnectionForm {
            name: "Cache".into(),
            host: "cache".into(),
            ..empty_form(Engine::Redis, None)
        };
        let with_db = ConnectionForm {
            database: "shop".into(),
            ..redis.clone()
        };
        assert!(errors(&with_db)["database"].contains("Redis has no database name"));
        for redis_db in ["65536", "-1", "1.5", "x", ""] {
            let mut form = redis.clone();
            form.options.redis_db = redis_db.into();
            assert!(
                errors(&form)["options.redisDb"].contains("0 to 65535"),
                "{redis_db}"
            );
        }
        for redis_db in ["0", "3", "16", "63", "65535"] {
            let mut form = redis.clone();
            form.options.redis_db = redis_db.into();
            assert!(errors(&form).is_empty(), "{redis_db}");
        }
        let mut pg = valid();
        pg.options.redis_db = "2".into();
        assert!(errors(&pg)["options.redisDb"].contains("only applies to Redis"));
    }

    #[test]
    fn checks_tls_file_pairs_and_disabled_tls() {
        let mut cert = valid();
        cert.tls.client_cert_path = "/c.crt".into();
        assert!(errors(&cert)["tls.clientKeyPath"].contains("needs its key"));
        let mut disabled = valid();
        disabled.tls.mode = TlsMode::Disable;
        disabled.tls.ca_path = "/ca.pem".into();
        assert!(errors(&disabled)["tls.mode"].contains("TLS is disabled"));
    }

    #[test]
    fn requires_ssh_fields_only_when_the_tunnel_is_on() {
        let mut off = valid();
        off.ssh.host = String::new();
        assert!(errors(&off).is_empty());
        let mut on = valid();
        on.ssh.enabled = true;
        on.ssh.auth = SshAuthMethod::KeyFile;
        on.ssh.port = String::new();
        assert_eq!(
            errors(&on).into_keys().collect::<Vec<_>>(),
            ["ssh.host", "ssh.keyPath", "ssh.port", "ssh.username"]
        );
    }

    #[test]
    fn checks_the_statement_timeout_and_init_sql_size() {
        let mut zero = valid();
        zero.options.statement_timeout_ms = "0".into();
        assert!(errors(&zero)["options.statementTimeoutMs"].contains("between 1 ms and 24 hours"));
        let mut long = valid();
        long.options.statement_timeout_ms = "86400001".into();
        assert!(!errors(&long).is_empty());
        let mut big = valid();
        big.options.init_sql = "é".repeat(40_000);
        assert!(errors(&big)["options.initSql"].contains("64 KB"));
    }

    #[test]
    fn converts_to_the_backend_input_like_the_server_normalizes_it() {
        let mut form = ConnectionForm {
            name: " Orders ".into(),
            database: " shop ".into(),
            environment: Environment::Production,
            port: String::new(),
            password: "pw".into(),
            ..valid()
        };
        form.options.confirm_destructive = false;
        let out = to_submit(&form);
        assert_eq!(out.input.name, "Orders");
        assert_eq!(out.input.database.as_deref(), Some("shop"));
        assert_eq!(out.input.port, None);
        assert_eq!(out.input.username, None);
        assert_eq!(out.input.folder_id, None);
        assert!(out.input.options.confirm_destructive);
        assert_eq!(out.input.options.statement_timeout_ms, None);
        assert_eq!(out.input.options.redis_db, 0);
        assert!(!out.input.ssh.enabled);
        assert_eq!(out.input.ssh.port, 22);
        assert_eq!(out.input.ssh.key_path, None);
        assert_eq!(out.password.as_deref(), Some("pw"));
        assert_eq!(out.ssh_secret, None);
    }

    #[test]
    fn submits_a_valid_port_of_a_switched_off_tunnel_and_the_default_for_junk() {
        let mut kept = valid();
        kept.ssh.port = "2222".into();
        assert_eq!(to_submit(&kept).input.ssh.port, 2222);
        for port in ["22a", "70000", "0", "", " "] {
            let mut form = valid();
            form.ssh.port = port.into();
            assert!(errors(&form).is_empty(), "{port}");
            assert_eq!(to_submit(&form).input.ssh.port, 22, "{port}");
        }
    }

    #[test]
    fn keys_a_connection_test_by_what_decides_the_connection_not_by_name_or_color() {
        let base = ConnectionForm {
            password: "pw".into(),
            ..valid()
        };
        let key = test_key(&to_submit(&base));
        assert_eq!(key.len(), 64);
        assert!(!key.contains("pw"));
        let cosmetic = ConnectionForm {
            name: "Other".into(),
            color: "blue".into(),
            environment: Environment::Production,
            ..base.clone()
        };
        assert_eq!(test_key(&to_submit(&cosmetic)), key);
        for changed in [
            ConnectionForm {
                host: "db2.internal".into(),
                ..base.clone()
            },
            ConnectionForm {
                username: "kim".into(),
                ..base.clone()
            },
            ConnectionForm {
                password: "other".into(),
                ..base.clone()
            },
        ] {
            assert_ne!(test_key(&to_submit(&changed)), key);
        }
        let mut tunnel = base.clone();
        tunnel.ssh.enabled = true;
        assert_ne!(test_key(&to_submit(&tunnel)), key);
    }

    #[test]
    fn round_trips_a_saved_profile() {
        let form = ConnectionForm {
            port: "6543".into(),
            username: "kim".into(),
            ..valid()
        };
        let submit = to_submit(&form);
        let input = submit.input.clone();
        let profile = ConnectionProfile {
            id: "id".into(),
            workspace_id: "personal".into(),
            folder_id: input.folder_id.clone(),
            name: input.name.clone(),
            color: input.color.clone(),
            sort_order: 0,
            engine: input.engine,
            host: input.host.clone(),
            port: 6543,
            database: input.database.clone(),
            username: input.username.clone(),
            environment: input.environment,
            tls: input.tls.clone(),
            ssh: input.ssh.clone(),
            options: input.options.clone(),
            saved_secrets: Vec::new(),
            created_at: 0,
            updated_at: 0,
            version: 1,
        };
        assert_eq!(to_submit(&form_from_profile(&profile)).input, input);
    }

    #[test]
    fn marks_required_fields_including_conditional_ones() {
        assert_eq!(required_fields(&valid()), ["name", "host"]);
        let mut ssh = ConnectionForm {
            name: String::new(),
            ..valid()
        };
        ssh.ssh.enabled = true;
        ssh.ssh.auth = SshAuthMethod::KeyFile;
        assert_eq!(
            required_fields(&ssh),
            [
                "name",
                "host",
                "ssh.host",
                "ssh.port",
                "ssh.username",
                "ssh.keyPath"
            ]
        );
        let mut cert = valid();
        cert.tls.client_cert_path = "/c".into();
        assert!(required_fields(&cert).contains(&"tls.clientKeyPath"));
        assert!(!required_fields(&valid()).contains(&"tls.clientKeyPath"));
        let redis = empty_form(Engine::Redis, None);
        assert!(required_fields(&redis).contains(&"options.redisDb"));
    }

    #[test]
    fn maps_server_validation_messages_to_fields() {
        assert_eq!(
            field_for_server_message("Enter the SSH user."),
            Some("ssh.username")
        );
        assert_eq!(
            field_for_server_message(
                "The host name cannot contain spaces and can be at most 255 characters."
            ),
            Some("host")
        );
        assert_eq!(
            field_for_server_message(
                "Init command on line 2: AUTH cannot be an init command: it puts a password in the init text"
            ),
            Some("options.initSql")
        );
        assert_eq!(field_for_server_message("Something new."), None);
    }

    #[test]
    fn every_form_message_maps_back_to_its_field() {
        let mut broken = ConnectionForm {
            name: String::new(),
            color: "Not A Token".into(),
            host: String::new(),
            port: "0".into(),
            ..valid()
        };
        broken.tls.mode = TlsMode::Disable;
        broken.tls.ca_path = "/ca".into();
        broken.ssh.enabled = true;
        broken.ssh.auth = SshAuthMethod::KeyFile;
        broken.ssh.port = "0".into();
        broken.options.statement_timeout_ms = "0".into();
        broken.options.init_sql = "x".repeat(70_000);
        broken.options.redis_db = "3".into();
        for issue in validate_form(&broken) {
            if issue.field == "options.redisDb" {
                // Only the form knows this rule: the server ignores the
                // number for other engines.
                continue;
            }
            assert_eq!(
                field_for_server_message(&issue.message),
                Some(issue.field),
                "{}",
                issue.message
            );
        }
    }

    #[test]
    fn debug_output_never_shows_a_typed_secret() {
        let mut form = valid();
        form.password = "hunter2".into();
        form.ssh.secret = "ssh-secret".into();
        form.tls.passphrase = "tls-secret".into();
        let printed = format!("{form:?} {:?}", to_submit(&form));
        for secret in ["hunter2", "ssh-secret", "tls-secret"] {
            assert!(!printed.contains(secret), "{printed}");
        }
    }

    #[test]
    fn switching_the_engine_drops_what_only_the_old_engine_used() {
        let mut form = empty_form(Engine::Postgres, None);
        form.port = "5432".into();
        form.database = "shop".into();
        let redis = switch_engine(&form, Engine::Redis);
        assert_eq!(redis.engine, Engine::Redis);
        assert_eq!(redis.port, "", "the old default port goes");
        assert_eq!(redis.database, "");

        let mut custom = redis.clone();
        custom.port = "7000".into();
        custom.options.redis_db = "3".into();
        let mysql = switch_engine(&custom, Engine::Mysql);
        assert_eq!(mysql.port, "7000", "a port the user chose stays");
        assert_eq!(mysql.options.redis_db, "0");
        assert_eq!(switch_engine(&mysql, Engine::Mysql), mysql);
    }
}
