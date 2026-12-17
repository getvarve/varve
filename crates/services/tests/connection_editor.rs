//! The connection editor's save and the connect flow with prompts
//! (`varve_services::connection_editor`), on real services with a memory
//! keychain.
//!
//! The ignored tests need PostgreSQL 18 of `dev/docker-compose.yml`
//! (`VARVE_SERVICES_HOST`, `VARVE_SERVICES_PG18_PORT`, default
//! `127.0.0.1:54318`, password `varve_dev`). Run with
//! `cargo test -p varve-services --test connection_editor -- --include-ignored`.

// The services' `CmdError` is large; tests take it as it is.
#![allow(clippy::result_large_err)]

use std::sync::Arc;

use varve_core::Engine;
use varve_records::SecretKindName;
use varve_secrets::MemoryStore;
use varve_services::commands::{CmdError, Services};
use varve_services::connect_flow::TypedSecretVault;
use varve_services::connection_editor::{
    Answer, ConnectFlows, FlowStep, Purpose, SaveOutcome, SecretInputText, save_connection_form,
};
use varve_services::connection_form::{ConnectionForm, empty_form};

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct Fixture {
    services: Arc<Services>,
    vault: Arc<TypedSecretVault>,
    flows: ConnectFlows,
    dir: std::path::PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixture(name: &str) -> Result<Fixture, Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!(
        "varve-connection-editor-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let host = varve_services::build_host(&[])?;
    let store = Arc::new(varve_services::open_store(&dir, &host)?);
    let services =
        varve_services::build_services(store, &dir, &host, Arc::new(MemoryStore::default()))?;
    Ok(Fixture {
        services,
        vault: Arc::new(TypedSecretVault::default()),
        flows: ConnectFlows::default(),
        dir,
    })
}

fn host() -> String {
    std::env::var("VARVE_SERVICES_HOST").unwrap_or_else(|_| "127.0.0.1".into())
}

fn pg18_port() -> String {
    std::env::var("VARVE_SERVICES_PG18_PORT").unwrap_or_else(|_| "54318".into())
}

fn pg_form(name: &str) -> ConnectionForm {
    ConnectionForm {
        name: name.into(),
        host: host(),
        port: pg18_port(),
        database: "varve".into(),
        username: "varve".into(),
        ..empty_form(Engine::Postgres, None)
    }
}

fn saved(outcome: SaveOutcome) -> Result<varve_records::ConnectionProfile, String> {
    match outcome {
        SaveOutcome::Saved { profile, .. } => Ok(*profile),
        other => Err(format!("not saved: {other:?}")),
    }
}

#[tokio::test]
async fn a_form_with_issues_stores_nothing() -> TestResult {
    let f = fixture("issues")?;
    let form = ConnectionForm {
        name: String::new(),
        ..pg_form("x")
    };
    let outcome = save_connection_form(&f.services, &f.vault, None, &form).await;
    let SaveOutcome::Invalid { issues, message } = outcome else {
        return Err(format!("expected issues, got {outcome:?}").into());
    };
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].field, "name");
    assert_eq!(message, None);
    assert!(f.services.tree()?.connections.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_rule_only_the_server_knows_lands_on_its_field() -> TestResult {
    let f = fixture("server-rule")?;
    let mut form = ConnectionForm {
        name: "Cache".into(),
        host: host(),
        ..empty_form(Engine::Redis, None)
    };
    form.options.init_sql = "AUTH hunter2".into();
    let outcome = save_connection_form(&f.services, &f.vault, None, &form).await;
    let SaveOutcome::Invalid { issues, .. } = outcome else {
        return Err(format!("expected issues, got {outcome:?}").into());
    };
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].field, "options.initSql");
    assert!(!issues[0].message.contains("hunter2"));
    Ok(())
}

#[tokio::test]
async fn a_password_to_save_goes_to_the_keychain() -> TestResult {
    let f = fixture("save-password")?;
    let form = ConnectionForm {
        password: "varve_dev".into(),
        ..pg_form("Orders")
    };
    let profile = saved(save_connection_form(&f.services, &f.vault, None, &form).await)?;
    assert_eq!(profile.saved_secrets, [SecretKindName::DbPassword]);
    assert!(f.vault.typed_of(&profile.id).is_empty());
    Ok(())
}

#[tokio::test]
async fn a_password_not_to_save_stays_in_memory_until_the_server_changes() -> TestResult {
    let f = fixture("typed-password")?;
    let form = ConnectionForm {
        password: "varve_dev".into(),
        save_password: false,
        ..pg_form("Orders")
    };
    let profile = saved(save_connection_form(&f.services, &f.vault, None, &form).await)?;
    assert!(profile.saved_secrets.is_empty());
    assert_eq!(
        f.vault.typed_of(&profile.id).password.as_deref(),
        Some("varve_dev")
    );

    // A cosmetic edit keeps it.
    let renamed = ConnectionForm {
        name: "Orders (renamed)".into(),
        ..pg_form("Orders")
    };
    let profile =
        saved(save_connection_form(&f.services, &f.vault, Some(&profile.id), &renamed).await)?;
    assert_eq!(
        f.vault.typed_of(&profile.id).password.as_deref(),
        Some("varve_dev")
    );

    // Another server drops it: it must never reach a host the user just typed in.
    let moved = ConnectionForm {
        host: "db.example.invalid".into(),
        ..pg_form("Orders")
    };
    let profile =
        saved(save_connection_form(&f.services, &f.vault, Some(&profile.id), &moved).await)?;
    assert!(f.vault.typed_of(&profile.id).is_empty());
    Ok(())
}

#[tokio::test]
async fn testing_a_form_with_issues_tries_nothing() -> TestResult {
    let f = fixture("test-issues")?;
    let form = ConnectionForm {
        host: String::new(),
        ..pg_form("x")
    };
    let step = f.flows.test_form(&f.services, &f.vault, None, &form).await;
    let FlowStep::Invalid { issues } = step else {
        return Err(format!("expected issues, got {step:?}").into());
    };
    assert_eq!(issues[0].field, "host");
    Ok(())
}

#[tokio::test]
async fn a_refused_connection_fails_without_a_prompt() -> TestResult {
    let f = fixture("refused")?;
    let form = ConnectionForm {
        host: "127.0.0.1".into(),
        port: "1".into(),
        ..pg_form("Nothing here")
    };
    let profile = saved(save_connection_form(&f.services, &f.vault, None, &form).await)?;
    let result = f
        .flows
        .start_saved(
            &f.services,
            &f.vault,
            &profile.id,
            Purpose::Open,
            &Default::default(),
            true,
        )
        .await;
    assert!(
        matches!(result, Err(CmdError::Session { .. })),
        "{result:?}"
    );
    Ok(())
}

#[tokio::test]
async fn an_answer_to_a_closed_prompt_is_not_found() -> TestResult {
    let f = fixture("closed-prompt")?;
    let result = f
        .flows
        .answer(&f.services, &f.vault, 42, Answer::Trust(true))
        .await;
    assert!(
        matches!(result, Err(CmdError::NotFound { .. })),
        "{result:?}"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "needs PostgreSQL 18 of dev/docker-compose.yml"]
async fn connecting_asks_for_the_password_again_after_a_wrong_one_and_saves_it() -> TestResult {
    let f = fixture("prompt")?;
    let profile =
        saved(save_connection_form(&f.services, &f.vault, None, &pg_form("PG 18")).await)?;
    let first = f
        .flows
        .start_saved(
            &f.services,
            &f.vault,
            &profile.id,
            Purpose::Open,
            &Default::default(),
            true,
        )
        .await?;
    let FlowStep::AskSecret {
        flow_id,
        secret: SecretKindName::DbPassword,
        connection_name,
        reason,
        ..
    } = first
    else {
        return Err(format!("expected a password prompt, got {first:?}").into());
    };
    assert_eq!(connection_name, "PG 18");
    // No password was sent yet: its absence is why the prompt opens, not an error.
    assert_eq!(reason, None);

    let wrong = f
        .flows
        .answer(
            &f.services,
            &f.vault,
            flow_id,
            Answer::Secret {
                value: SecretInputText("not it".into()),
                save: true,
            },
        )
        .await?;
    let FlowStep::AskSecret {
        flow_id, reason, ..
    } = wrong
    else {
        return Err(format!("expected the prompt again, got {wrong:?}").into());
    };
    assert!(reason.is_some(), "the server's refusal is shown");

    let done = f
        .flows
        .answer(
            &f.services,
            &f.vault,
            flow_id,
            Answer::Secret {
                value: SecretInputText("varve_dev".into()),
                save: true,
            },
        )
        .await?;
    let FlowStep::Connected { session, warnings } = done else {
        return Err(format!("expected a session, got {done:?}").into());
    };
    assert!(warnings.is_empty());
    assert_eq!(session.connection_id, profile.id);
    let stored = f.services.records.connection(&profile.id)?;
    assert_eq!(stored.saved_secrets, [SecretKindName::DbPassword]);
    f.services.close_session(&session.id).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "needs PostgreSQL 18 of dev/docker-compose.yml"]
async fn the_editor_tests_unsaved_input_and_a_saved_profile_without_remembering() -> TestResult {
    let f = fixture("editor-test")?;
    let typed = ConnectionForm {
        password: "varve_dev".into(),
        ..pg_form("PG 18")
    };
    let step = f.flows.test_form(&f.services, &f.vault, None, &typed).await;
    assert!(matches!(step, FlowStep::Tested { .. }), "{step:?}");

    let unsaved_password = ConnectionForm {
        save_password: false,
        ..typed.clone()
    };
    let profile =
        saved(save_connection_form(&f.services, &f.vault, None, &pg_form("PG 18")).await)?;
    let step = f
        .flows
        .test_form(&f.services, &f.vault, Some(&profile.id), &unsaved_password)
        .await;
    assert!(matches!(step, FlowStep::Tested { .. }), "{step:?}");
    assert!(
        f.vault.typed_of(&profile.id).is_empty(),
        "the editor's test remembers nothing"
    );
    Ok(())
}

#[tokio::test]
async fn a_failed_editor_test_says_what_to_show() -> TestResult {
    let f = fixture("editor-test-failed")?;
    let form = ConnectionForm {
        host: "127.0.0.1".into(),
        port: "1".into(),
        ..pg_form("Nothing here")
    };
    let step = f.flows.test_form(&f.services, &f.vault, None, &form).await;
    let FlowStep::TestFailed { title, message } = step else {
        return Err(format!("expected a failure, got {step:?}").into());
    };
    assert_eq!(title, "Could not connect");
    assert!(!message.is_empty());
    Ok(())
}

#[tokio::test]
#[ignore = "needs PostgreSQL 18 of dev/docker-compose.yml"]
async fn an_editor_test_without_the_password_asks_for_it() -> TestResult {
    let f = fixture("editor-test-no-password")?;
    let step = f
        .flows
        .test_form(&f.services, &f.vault, None, &pg_form("PG 18"))
        .await;
    let FlowStep::TestFailed { title, message } = step else {
        return Err(format!("expected a failure, got {step:?}").into());
    };
    // Unsaved input is tried as typed, without asking. The driver refuses a
    // password that was never entered: the test says to enter it.
    assert_eq!(title, "Database password needed");
    assert_eq!(
        message,
        "Enter the database password on the General tab to test."
    );
    Ok(())
}

#[tokio::test]
#[ignore = "needs PostgreSQL 18 of dev/docker-compose.yml"]
async fn an_editor_test_with_a_wrong_password_shows_the_refusal() -> TestResult {
    let f = fixture("editor-test-wrong-password")?;
    let mut form = pg_form("PG 18");
    form.password = "not it".into();
    let step = f.flows.test_form(&f.services, &f.vault, None, &form).await;
    let FlowStep::TestFailed { title, message } = step else {
        return Err(format!("expected a failure, got {step:?}").into());
    };
    assert_eq!(title, "Authentication failed");
    assert!(message.contains("password"), "{message}");
    Ok(())
}

#[tokio::test]
async fn opening_another_database_needs_its_name() -> TestResult {
    let f = fixture("database-name")?;
    let profile =
        saved(save_connection_form(&f.services, &f.vault, None, &pg_form("PG 18")).await)?;
    let result = f
        .flows
        .start_saved(
            &f.services,
            &f.vault,
            &profile.id,
            Purpose::OpenDatabase("  ".into()),
            &Default::default(),
            true,
        )
        .await;
    assert!(
        matches!(result, Err(CmdError::Invalid { .. })),
        "{result:?}"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "needs PostgreSQL 18 of dev/docker-compose.yml"]
async fn opening_another_database_asks_for_the_password_and_connects_to_it() -> TestResult {
    let f = fixture("other-database")?;
    let profile =
        saved(save_connection_form(&f.services, &f.vault, None, &pg_form("PG 18")).await)?;
    let first = f
        .flows
        .start_saved(
            &f.services,
            &f.vault,
            &profile.id,
            Purpose::OpenDatabase("postgres".into()),
            &Default::default(),
            true,
        )
        .await?;
    let FlowStep::AskSecret {
        flow_id,
        secret: SecretKindName::DbPassword,
        ..
    } = first
    else {
        return Err(format!("expected a password prompt, got {first:?}").into());
    };
    let done = f
        .flows
        .answer(
            &f.services,
            &f.vault,
            flow_id,
            Answer::Secret {
                value: SecretInputText("varve_dev".into()),
                save: false,
            },
        )
        .await?;
    let FlowStep::Connected { session, .. } = done else {
        return Err(format!("expected a session, got {done:?}").into());
    };
    assert_eq!(session.connection_id, profile.id);
    assert_eq!(session.database.as_deref(), Some("postgres"));
    f.services.close_session(&session.id).await?;
    Ok(())
}
