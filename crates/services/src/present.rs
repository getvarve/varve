//! What an interface shows for an error: a title and a message, plus the
//! server's code, detail and hint when the driver gave them.
//!
//! Moved out of the Vue UI (`packages/ui/src/api/errors.ts`:
//! `presentError`, `secretLabel`) so the native apps show the same words.

use serde::Serialize;
use varve_catalog::CatalogError;
use varve_driver::{DriverError, ErrorKind};
use varve_live_stats::sql::LiveError;
use varve_records::SecretKindName;

use crate::commands::CmdError;
use crate::sessions::SessionError;

/// Title, message and extra lines for an error, for toasts, panels and
/// dialogs.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PresentedError {
    /// A few words: `Authentication failed`.
    pub title: String,
    /// What happened, as the services or the server said it.
    pub message: String,
    /// The server's error code (`28P01`) or the tunnel's (`host_key_unknown`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// The server's detail line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The server's hint.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl PresentedError {
    fn new(title: &str, message: impl Into<String>) -> Self {
        Self {
            title: title.to_owned(),
            message: message.into(),
            code: None,
            detail: None,
            hint: None,
        }
    }
}

/// The secret's name in a sentence: `database password`.
#[must_use]
pub fn secret_label(kind: SecretKindName) -> &'static str {
    match kind {
        SecretKindName::DbPassword => "database password",
        SecretKindName::SshPassword => "SSH password",
        SecretKindName::SshKeyPassphrase => "SSH key passphrase",
        SecretKindName::TlsKeyPassphrase => "TLS key passphrase",
    }
}

/// The title of a test that needs a secret first: "Database password needed".
fn secret_needed_title(kind: SecretKindName) -> String {
    let label = secret_label(kind);
    let mut chars = label.chars();
    let first = chars.next().map(|c| c.to_uppercase().collect::<String>());
    format!("{}{} needed", first.unwrap_or_default(), chars.as_str())
}

fn driver_title(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::Connect => "Could not connect",
        ErrorKind::Auth => "Authentication failed",
        ErrorKind::Tls => "TLS failed",
        ErrorKind::Timeout => "Timed out",
        ErrorKind::Cancelled => "Cancelled",
        ErrorKind::Query => "Query failed",
        ErrorKind::ReadOnly => "Read-only connection",
        ErrorKind::Unsupported => "Not supported",
        ErrorKind::Protocol => "Protocol error",
        ErrorKind::ConnectionLost => "Connection lost",
    }
}

fn present_driver(error: &DriverError) -> PresentedError {
    PresentedError {
        code: error.code.clone(),
        detail: error.detail.clone(),
        hint: error.hint.clone(),
        ..PresentedError::new(driver_title(error.kind), error.message.clone())
    }
}

fn present_catalog(error: &CatalogError) -> PresentedError {
    const TITLE: &str = "Could not read the database objects";
    match error {
        CatalogError::Driver { error } => present_driver(error),
        CatalogError::NeedsConfirmation { message, warnings } => PresentedError::new(
            "Confirmation needed",
            if warnings.is_empty() {
                message.clone()
            } else {
                warnings.join(" ")
            },
        ),
        CatalogError::Unsupported { message } => {
            PresentedError::new("Not supported", message.clone())
        }
        CatalogError::NotFound { message }
        | CatalogError::Invalid { message }
        | CatalogError::Unexpected { message } => PresentedError::new(TITLE, message.clone()),
    }
}

fn present_live(error: &LiveError) -> PresentedError {
    const TITLE: &str = "The server panel failed";
    match error {
        LiveError::PermissionDenied { message, code } => PresentedError {
            code: code.clone(),
            ..PresentedError::new("Permission denied", message.clone())
        },
        LiveError::OwnConnection { id } => PresentedError::new(
            "Not possible here",
            format!(
                "Connection {id} is this panel's own connection and cannot be killed from here."
            ),
        ),
        LiveError::Driver { error } => present_driver(error),
        LiveError::Unsupported { message } => PresentedError::new("Not supported", message.clone()),
        LiveError::NotFound { message }
        | LiveError::Invalid { message }
        | LiveError::Unexpected { message } => PresentedError::new(TITLE, message.clone()),
    }
}

/// What an interface shows for `error`.
#[must_use]
pub fn present_error(error: &CmdError) -> PresentedError {
    match error {
        CmdError::Invalid { message } => PresentedError::new("Check the input", message.clone()),
        CmdError::NotFound { message } => PresentedError::new("Not found", message.clone()),
        CmdError::Keychain { message, .. } => {
            PresentedError::new("Keychain error", message.clone())
        }
        CmdError::ReadOnly { message } => {
            PresentedError::new("Read-only connection", message.clone())
        }
        CmdError::ReconnectRequired { message } => {
            PresentedError::new("Reconnect needed", message.clone())
        }
        CmdError::Catalog { error } => present_catalog(error),
        CmdError::Live { error } => present_live(error),
        CmdError::Internal { message } => {
            PresentedError::new("Something went wrong", message.clone())
        }
        CmdError::SecretRequired { secret } => PresentedError::new(
            "Secret needed",
            format!("Enter the {} to continue.", secret_label(*secret)),
        ),
        CmdError::Tunnel { message, code, .. } => PresentedError {
            code: Some(code.clone()),
            ..PresentedError::new("SSH tunnel failed", message.clone())
        },
        CmdError::Session { error } => match error {
            SessionError::NotFound { .. } => PresentedError::new(
                "Session closed",
                "This session is no longer open. Reconnect to continue.",
            ),
            SessionError::NoDriver { engine } => PresentedError::new(
                "No driver",
                format!("This app has no driver for {}.", engine_word(*engine)),
            ),
            SessionError::OpenTransaction { message } => {
                PresentedError::new("Transaction open", message.clone())
            }
            SessionError::ConfirmationRequired { statements, .. } => PresentedError::new(
                "Confirmation needed",
                format!(
                    "This script contains destructive statements ({}).",
                    statements.join(", ")
                ),
            ),
            SessionError::Driver { error } => present_driver(error),
        },
    }
}

/// What the connection editor shows when its test fails: a missing secret
/// says where in the editor to type it, and the server's code, detail and
/// hint go after the message in brackets.
#[must_use]
pub fn present_test_failure(error: &CmdError) -> PresentedError {
    if let CmdError::SecretRequired { secret } = error {
        let message = match secret {
            SecretKindName::DbPassword => {
                "Enter the database password on the General tab to test.".to_owned()
            }
            SecretKindName::TlsKeyPassphrase => {
                "The TLS client key is encrypted. Enter its passphrase on the TLS tab to test."
                    .to_owned()
            }
            other => format!("Enter the {} on the SSH tab to test.", secret_label(*other)),
        };
        return PresentedError::new(&secret_needed_title(*secret), message);
    }
    let shown = present_error(error);
    let extra = [&shown.code, &shown.detail, &shown.hint]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" · ");
    let message = if extra.is_empty() {
        shown.message.clone()
    } else {
        format!("{} ({extra})", shown.message)
    };
    PresentedError {
        title: shown.title.clone(),
        message,
        ..PresentedError::new("", "")
    }
}

/// The engine's serde name (`postgres`), as the Vue UI writes it.
fn engine_word(engine: varve_core::Engine) -> String {
    serde_json::to_value(engine)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{engine:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn driver(kind: ErrorKind) -> DriverError {
        DriverError {
            kind,
            message: "password authentication failed for user \"varve\"".into(),
            code: Some("28P01".into()),
            detail: None,
            hint: Some("Check the password.".into()),
            position: None,
            partial: None,
        }
    }

    #[test]
    fn a_driver_error_keeps_its_code_and_hint_under_the_kind_title() {
        let error = CmdError::Session {
            error: SessionError::Driver {
                error: driver(ErrorKind::Auth),
            },
        };
        let shown = present_error(&error);
        assert_eq!(shown.title, "Authentication failed");
        assert_eq!(shown.code.as_deref(), Some("28P01"));
        assert_eq!(shown.hint.as_deref(), Some("Check the password."));
        assert_eq!(shown.detail, None);
    }

    #[test]
    fn a_test_that_needs_a_secret_names_it_in_the_title() {
        let password = present_test_failure(&CmdError::SecretRequired {
            secret: SecretKindName::DbPassword,
        });
        assert_eq!(password.title, "Database password needed");
        assert_eq!(
            password.message,
            "Enter the database password on the General tab to test."
        );
        let ssh = present_test_failure(&CmdError::SecretRequired {
            secret: SecretKindName::SshKeyPassphrase,
        });
        assert_eq!(ssh.title, "SSH key passphrase needed");
        assert_eq!(
            ssh.message,
            "Enter the SSH key passphrase on the SSH tab to test."
        );
    }

    #[test]
    fn a_missing_secret_names_it_in_words() {
        let shown = present_error(&CmdError::SecretRequired {
            secret: SecretKindName::SshKeyPassphrase,
        });
        assert_eq!(shown.title, "Secret needed");
        assert_eq!(shown.message, "Enter the SSH key passphrase to continue.");
    }

    #[test]
    fn a_tunnel_error_carries_the_tunnel_code() {
        let shown = present_error(&CmdError::Tunnel {
            message: "The SSH server refused the key.".into(),
            code: "auth_failed".into(),
            fingerprints: Vec::new(),
            presented_key: None,
            host: None,
            port: None,
        });
        assert_eq!(shown.title, "SSH tunnel failed");
        assert_eq!(shown.code.as_deref(), Some("auth_failed"));
    }

    #[test]
    fn session_errors_read_like_the_vue_ui() {
        let closed = present_error(&CmdError::Session {
            error: SessionError::NotFound {
                session_id: "s1".into(),
            },
        });
        assert_eq!(closed.title, "Session closed");
        let confirm = present_error(&CmdError::Session {
            error: SessionError::ConfirmationRequired {
                environment: varve_records::Environment::Production,
                statements: vec!["DROP".into(), "TRUNCATE".into()],
            },
        });
        assert_eq!(
            confirm.message,
            "This script contains destructive statements (DROP, TRUNCATE)."
        );
        let no_driver = present_error(&CmdError::Session {
            error: SessionError::NoDriver {
                engine: varve_core::Engine::Mariadb,
            },
        });
        assert_eq!(no_driver.message, "This app has no driver for mariadb.");
    }

    #[test]
    fn catalog_and_live_errors_use_their_own_titles() {
        let confirm = present_error(&CmdError::Catalog {
            error: CatalogError::NeedsConfirmation {
                message: "fallback".into(),
                warnings: vec!["Drops data.".into(), "Locks the table.".into()],
            },
        });
        assert_eq!(confirm.title, "Confirmation needed");
        assert_eq!(confirm.message, "Drops data. Locks the table.");
        let unexpected = present_error(&CmdError::Catalog {
            error: CatalogError::Unexpected {
                message: "no rows".into(),
            },
        });
        assert_eq!(unexpected.title, "Could not read the database objects");
        assert_eq!(unexpected.message, "no rows");
        let own = present_error(&CmdError::Live {
            error: LiveError::OwnConnection { id: 7 },
        });
        assert_eq!(own.title, "Not possible here");
        assert!(own.message.starts_with("Connection 7 is this panel's own"));
        let denied = present_error(&CmdError::Live {
            error: LiveError::PermissionDenied {
                message: "must be superuser".into(),
                code: Some("42501".into()),
            },
        });
        assert_eq!(denied.title, "Permission denied");
        assert_eq!(denied.code.as_deref(), Some("42501"));
    }

    #[test]
    fn plain_errors_get_their_kind_title() {
        let cases = [
            (
                CmdError::Invalid {
                    message: "m".into(),
                },
                "Check the input",
            ),
            (
                CmdError::NotFound {
                    message: "m".into(),
                },
                "Not found",
            ),
            (
                CmdError::Keychain {
                    message: "m".into(),
                    profile: None,
                },
                "Keychain error",
            ),
            (
                CmdError::ReadOnly {
                    message: "m".into(),
                },
                "Read-only connection",
            ),
            (
                CmdError::ReconnectRequired {
                    message: "m".into(),
                },
                "Reconnect needed",
            ),
            (
                CmdError::Internal {
                    message: "m".into(),
                },
                "Something went wrong",
            ),
        ];
        for (error, title) in cases {
            let shown = present_error(&error);
            assert_eq!(shown.title, title);
            assert_eq!(shown.message, "m");
        }
    }

    #[test]
    fn a_failed_editor_test_says_where_to_type_the_secret() {
        let db = present_test_failure(&CmdError::SecretRequired {
            secret: SecretKindName::DbPassword,
        });
        assert_eq!(
            db.message,
            "Enter the database password on the General tab to test."
        );
        let ssh = present_test_failure(&CmdError::SecretRequired {
            secret: SecretKindName::SshKeyPassphrase,
        });
        assert_eq!(
            ssh.message,
            "Enter the SSH key passphrase on the SSH tab to test."
        );
        let tls = present_test_failure(&CmdError::SecretRequired {
            secret: SecretKindName::TlsKeyPassphrase,
        });
        assert!(tls.message.ends_with("on the TLS tab to test."));
    }

    #[test]
    fn a_failed_editor_test_puts_the_server_extras_in_brackets() {
        let shown = present_test_failure(&CmdError::Session {
            error: SessionError::Driver {
                error: driver(ErrorKind::Auth),
            },
        });
        assert_eq!(shown.title, "Authentication failed");
        assert_eq!(
            shown.message,
            "password authentication failed for user \"varve\" (28P01 · Check the password.)"
        );
        assert_eq!(shown.code, None);
    }
}
