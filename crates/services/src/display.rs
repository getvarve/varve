//! Words every interface shows for engines and environments, and how an
//! address is written.
//!
//! Moved out of the Vue UI (`packages/ui/src/lib/display.ts`: `ENGINE_INFO`,
//! `ENVIRONMENT_INFO`, `ENVIRONMENT_HELP`, `TLS_MODE_INFO`, `hostPort`) so the
//! native apps use the same words. Colors stay with each interface.

use serde::Serialize;
use varve_core::Engine;
use varve_driver::TlsMode;
use varve_records::Environment;

/// What an interface shows for an engine.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    /// The engine.
    pub engine: Engine,
    /// Two letters for small badges: `PG`, `MY`, `MA`, `RD`.
    pub code: &'static str,
    /// The product name.
    pub name: &'static str,
    /// The versions Varve supports.
    pub versions: &'static str,
    /// The port used when a profile names none.
    pub default_port: u16,
}

/// What an interface shows for an environment tag.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentInfo {
    /// The environment.
    pub environment: Environment,
    /// The name in forms and menus.
    pub label: &'static str,
    /// The word of the status bar's band.
    pub short: &'static str,
    /// The shorter word at the end of a connection's row in the sidebar,
    /// where it must fit next to the name at the narrowest sidebar. Words
    /// are in sentence case, like every label of the native app (the Tauri
    /// app keeps its own capitals in `packages/ui/src/lib/display.ts`).
    pub tag: &'static str,
    /// What the environment is for and what it changes.
    pub help: &'static str,
}

/// Every engine, in display order.
#[must_use]
pub fn engines() -> Vec<EngineInfo> {
    Engine::ALL
        .iter()
        .map(|&engine| engine_info(engine))
        .collect()
}

/// What an interface shows for `engine`.
#[must_use]
pub fn engine_info(engine: Engine) -> EngineInfo {
    let (code, name, versions) = match engine {
        Engine::Postgres => ("PG", "PostgreSQL", "13 and later"),
        Engine::Mysql => ("MY", "MySQL", "8.0 and later"),
        Engine::Mariadb => ("MA", "MariaDB", "10.6 and later"),
        Engine::Redis => ("RD", "Redis", "6.2 and later"),
    };
    EngineInfo {
        engine,
        code,
        name,
        versions,
        default_port: varve_records::default_port(engine),
    }
}

/// Every environment, from the safest to production.
#[must_use]
pub fn environments() -> Vec<EnvironmentInfo> {
    [
        Environment::Development,
        Environment::Test,
        Environment::Staging,
        Environment::Production,
    ]
    .into_iter()
    .map(environment_info)
    .collect()
}

/// What an interface shows for `environment`.
#[must_use]
pub fn environment_info(environment: Environment) -> EnvironmentInfo {
    let (label, short, tag, help) = match environment {
        Environment::Development => (
            "Development",
            "Dev",
            "Dev",
            "Local or personal databases. No extra safety checks beyond what you turn on.",
        ),
        Environment::Test => (
            "Test",
            "Test",
            "Test",
            "Shared test databases. Shown in blue so you can tell them apart from production.",
        ),
        Environment::Staging => (
            "Staging",
            "Staging",
            "Staging",
            "Pre-production copies. Shown in amber in the tree, on tabs and in the status bar.",
        ),
        Environment::Production => (
            "Production",
            "Production",
            "Prod",
            "Production shows red in the tree, on tabs and in the status bar. Destructive \
             statements always ask for confirmation, and you type the connection name before \
             they run.",
        ),
    };
    EnvironmentInfo {
        environment,
        label,
        short,
        tag,
        help,
    }
}

/// What an interface shows for a TLS mode.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TlsModeInfo {
    /// The mode.
    pub mode: TlsMode,
    /// The mode's name as PostgreSQL writes it (`verify-ca`).
    pub label: &'static str,
    /// What the mode does.
    pub help: &'static str,
}

/// Every TLS mode, from none to the strictest.
#[must_use]
pub fn tls_modes() -> Vec<TlsModeInfo> {
    [
        TlsMode::Disable,
        TlsMode::Prefer,
        TlsMode::Require,
        TlsMode::VerifyCa,
        TlsMode::VerifyFull,
    ]
    .into_iter()
    .map(tls_mode_info)
    .collect()
}

/// What an interface shows for `mode`.
#[must_use]
pub fn tls_mode_info(mode: TlsMode) -> TlsModeInfo {
    let (label, help) = match mode {
        TlsMode::Disable => (
            "disable",
            "No encryption. Only for local servers or trusted networks.",
        ),
        TlsMode::Prefer => (
            "prefer",
            "Uses TLS when the server offers it and falls back to an unencrypted connection \
             otherwise. For Redis, connects without TLS when the port answers plain Redis and \
             with TLS otherwise; for a Redis endpoint that accepts both, choose require so the \
             password is never sent unencrypted.",
        ),
        TlsMode::Require => (
            "require",
            "Always encrypts, but does not verify the server certificate.",
        ),
        TlsMode::VerifyCa => (
            "verify-ca",
            "Encrypts and verifies the server certificate against the CA certificate below.",
        ),
        TlsMode::VerifyFull => (
            "verify-full",
            "Encrypts, verifies the certificate against the CA and checks that it was issued \
             for this host name. Recommended for production.",
        ),
    };
    TlsModeInfo { mode, label, help }
}

/// `host:port`, with an IPv6 address in brackets (`[::1]:22`) so the port
/// stays readable.
#[must_use]
pub fn host_port(host: &str, port: u16) -> String {
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puts_ipv6_addresses_in_brackets() {
        assert_eq!(host_port("db.example.com", 5432), "db.example.com:5432");
        assert_eq!(host_port("::1", 22), "[::1]:22");
        assert_eq!(host_port("[::1]", 22), "[::1]:22");
        assert_eq!(host_port("10.0.0.1", 6379), "10.0.0.1:6379");
    }

    #[test]
    fn environment_tags_are_short_words_that_fit_the_narrowest_sidebar() {
        for info in environments() {
            assert!(info.tag.len() <= 7, "{} is too long", info.tag);
            assert!(!info.help.is_empty());
            for word in [info.tag, info.short] {
                let rest = word.get(1..).unwrap_or_default();
                assert_eq!(rest, rest.to_lowercase(), "{word} is not in sentence case");
            }
        }
    }

    #[test]
    fn every_tls_mode_has_the_words_of_the_vue_ui() {
        let modes = tls_modes();
        assert_eq!(modes.len(), 5);
        assert_eq!(tls_mode_info(TlsMode::VerifyCa).label, "verify-ca");
        assert!(modes.iter().all(|m| m.help.ends_with('.')));
        assert!(
            tls_mode_info(TlsMode::Prefer)
                .help
                .contains("otherwise. For Redis")
        );
    }

    #[test]
    fn every_engine_has_a_name_and_a_two_letter_code() {
        let all = engines();
        assert_eq!(all.len(), Engine::ALL.len());
        for info in all {
            assert_eq!(info.code.len(), 2);
            assert!(!info.name.is_empty());
        }
        assert_eq!(engine_info(Engine::Mariadb).name, "MariaDB");
    }

    #[test]
    fn serializes_with_camel_case_keys_and_the_serde_names_of_records() -> serde_json::Result<()> {
        let json = serde_json::to_value(environment_info(Environment::Production))?;
        assert_eq!(json["environment"], "production");
        assert_eq!(json["tag"], "Prod");
        let json = serde_json::to_value(engine_info(Engine::Postgres))?;
        assert_eq!(json["engine"], "postgres");
        Ok(())
    }
}
