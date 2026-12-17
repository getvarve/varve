//! Runs of the query screen (`varve_services::query_runs`) on real services:
//! what a run shows, a failure with its editor mark and partial results, the
//! confirmation for destructive statements, export and copy.
//!
//! The ignored tests need PostgreSQL 18 of `dev/docker-compose.yml`
//! (`VARVE_SERVICES_HOST`, `VARVE_SERVICES_PG18_PORT`, default
//! `127.0.0.1:54318`, password `varve_dev`). Run with
//! `cargo test -p varve-services --test query_runs -- --include-ignored`.

// The services' `CmdError` is large; tests take it as it is.
#![allow(clippy::result_large_err)]

use std::sync::Arc;

use varve_core::Engine;
use varve_records::Environment;
use varve_secrets::MemoryStore;
use varve_services::commands::Services;
use varve_services::connect_flow::TypedSecretVault;
use varve_services::connection_editor::{
    ConnectFlows, FlowStep, Purpose, SaveOutcome, save_connection_form,
};
use varve_services::connection_form::{ConnectionForm, empty_form};
use varve_services::query_runs::{QueryRuns, RunRequest, RunView};
use varve_services::query_view::{ExportFormat, ResultView};

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct Fixture {
    services: Arc<Services>,
    vault: Arc<TypedSecretVault>,
    dir: std::path::PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixture(name: &str) -> Result<Fixture, Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("varve-query-runs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let host = varve_services::build_host(&[])?;
    let store = Arc::new(varve_services::open_store(&dir, &host)?);
    let services =
        varve_services::build_services(store, &dir, &host, Arc::new(MemoryStore::default()))?;
    Ok(Fixture {
        services,
        vault: Arc::new(TypedSecretVault::default()),
        dir,
    })
}

/// A session on PostgreSQL 18 of a connection in `environment`.
async fn session(
    f: &Fixture,
    environment: Environment,
) -> Result<String, Box<dyn std::error::Error>> {
    let form = ConnectionForm {
        name: "PG 18".into(),
        host: std::env::var("VARVE_SERVICES_HOST").unwrap_or_else(|_| "127.0.0.1".into()),
        port: std::env::var("VARVE_SERVICES_PG18_PORT").unwrap_or_else(|_| "54318".into()),
        database: "varve".into(),
        username: "varve".into(),
        password: "varve_dev".into(),
        environment,
        ..empty_form(Engine::Postgres, None)
    };
    let SaveOutcome::Saved { profile, .. } =
        save_connection_form(&f.services, &f.vault, None, &form).await
    else {
        return Err("not saved".into());
    };
    let step = ConnectFlows::default()
        .start_saved(
            &f.services,
            &f.vault,
            &profile.id,
            Purpose::Open,
            &Default::default(),
            true,
        )
        .await?;
    let FlowStep::Connected { session, .. } = step else {
        return Err(format!("not connected: {step:?}").into());
    };
    Ok(session.id)
}

fn request(session_id: &str, doc: &str, text: &str, offset: usize, confirmed: bool) -> RunRequest {
    RunRequest {
        session_id: session_id.into(),
        text: text.into(),
        doc: doc.into(),
        offset,
        confirmed,
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL 18 of dev/docker-compose.yml"]
async fn a_run_shows_its_results_and_exports_and_copies_them() -> TestResult {
    let f = fixture("done")?;
    let id = session(&f, Environment::Development).await?;
    let runs = QueryRuns::default();
    let sql = "SET search_path TO public; SELECT 1 AS n, 'a,b' AS t, NULL AS z";
    let view = runs
        .run(&f.services, request(&id, sql, sql, 0, false))
        .await;
    let RunView::Done {
        run_id,
        results,
        open_result,
        ..
    } = view
    else {
        return Err(format!("expected results, got {view:?}").into());
    };
    assert_eq!(open_result, Some(1), "it opens on the result with rows");
    let ResultView::Rows { rows, .. } = &results[1] else {
        return Err("expected rows".into());
    };
    assert_eq!(
        rows[0].iter().map(|c| c.text.as_str()).collect::<Vec<_>>(),
        ["1", "a,b", "NULL"]
    );
    assert_eq!(runs.copy(run_id, 1, None)?, "1\ta,b\t");
    let path = f.dir.join("out.csv");
    let exported = runs.export(
        &f.services,
        run_id,
        1,
        ExportFormat::Csv,
        &path,
        vec!["PG 18".into()],
    )?;
    assert_eq!(std::fs::read_to_string(&path)?, "n,t,z\r\n1,\"a,b\",\r\n");
    assert_eq!((exported.rows, exported.warning), (1, None));
    Ok(())
}

#[tokio::test]
#[ignore = "needs PostgreSQL 18 of dev/docker-compose.yml"]
async fn a_failure_marks_the_token_in_the_editor() -> TestResult {
    let f = fixture("failed")?;
    let id = session(&f, Environment::Development).await?;
    let runs = QueryRuns::default();
    let doc = "-- first\nSELECT 1;\nSELECT * FROM no_such_table_q;";
    // Only the selection (the last statement) runs.
    let text = "SELECT 1;\nSELECT * FROM no_such_table_q;";
    let view = runs
        .run(&f.services, request(&id, doc, text, 9, false))
        .await;
    let RunView::Failed {
        mark,
        error,
        results,
        partial,
        lost,
        ..
    } = view
    else {
        return Err(format!("expected a failure, got {view:?}").into());
    };
    let mark = mark.ok_or("no mark")?;
    assert_eq!(&doc[mark.from..mark.to], "no_such_table_q");
    assert_eq!(mark.line, 3);
    assert!(
        error.message.contains("no_such_table_q"),
        "{}",
        error.message
    );
    assert_eq!(results.len(), 1, "the first statement's result is kept");
    assert_eq!(
        partial.first().map(String::as_str),
        Some("Statement 1 completed before the failure.")
    );
    assert!(!lost);
    Ok(())
}

#[tokio::test]
#[ignore = "needs PostgreSQL 18 of dev/docker-compose.yml"]
async fn a_destructive_run_on_production_asks_first() -> TestResult {
    let f = fixture("confirm")?;
    let id = session(&f, Environment::Production).await?;
    let runs = QueryRuns::default();
    let sql = "CREATE TEMP TABLE q_confirm (a int); DELETE FROM q_confirm";
    let view = runs
        .run(&f.services, request(&id, sql, sql, 0, false))
        .await;
    let RunView::Confirm {
        connection_name,
        statements,
        typed_name,
        ..
    } = view
    else {
        return Err(format!("expected a confirmation, got {view:?}").into());
    };
    assert_eq!(connection_name, "PG 18");
    assert!(typed_name);
    assert!(
        statements.iter().any(|s| s.label == "DELETE without WHERE"),
        "{statements:?}"
    );
    let confirmed = runs.run(&f.services, request(&id, sql, sql, 0, true)).await;
    assert!(matches!(confirmed, RunView::Done { .. }), "{confirmed:?}");
    Ok(())
}

#[tokio::test]
async fn a_run_on_an_unknown_session_says_it_is_lost() -> TestResult {
    let f = fixture("lost")?;
    let runs = QueryRuns::default();
    let view = runs
        .run(
            &f.services,
            request("nope", "SELECT 1", "SELECT 1", 0, false),
        )
        .await;
    assert!(
        matches!(
            view,
            RunView::Failed {
                lost: true,
                run_id: None,
                ..
            }
        ),
        "{view:?}"
    );
    Ok(())
}
