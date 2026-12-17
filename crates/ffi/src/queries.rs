//! Methods of the query screen: run, cancel, the run's values (copy, the
//! value panel, export), the query history and saved queries.
//!
//! A run answers with what to show (`varve_services::query_runs::RunView`)
//! and keeps its output under a run id; the app forgets a run it no longer
//! shows with `query_forget`.

// See `api.rs`: the services' `CmdError` is returned as it is.
#![allow(clippy::result_large_err)]

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use varve_activity::{ActivityEvent, Outcome};
use varve_services::query_runs::RunRequest;
use varve_services::query_view::{
    ExportFormat, SavedQueryForm, check_saved_query, format_duration, to_saved_query_input,
};

use crate::api::{CallError, Core, blocking, decode_required, encode};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Run {
    session_id: String,
    text: String,
    doc: String,
    offset: usize,
    #[serde(default)]
    confirmed: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionId {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RunId {
    run_id: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Copy {
    run_id: u64,
    result: usize,
    #[serde(default)]
    rows: Option<Vec<usize>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CellAt {
    run_id: u64,
    result: usize,
    row: usize,
    column: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Export {
    run_id: u64,
    result: usize,
    format: ExportFormat,
    path: PathBuf,
    #[serde(default)]
    objects: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct History {
    connection_id: String,
    #[serde(default)]
    limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FormOnly {
    form: SavedQueryForm,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SaveQuery {
    #[serde(default)]
    id: Option<String>,
    form: SavedQueryForm,
    #[serde(default)]
    connection_id: Option<String>,
    #[serde(default)]
    database: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ById {
    id: String,
}

/// An entry of the query history, as the history panel shows it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    /// Event id.
    pub id: String,
    /// When it ran, unix ms.
    pub occurred_at: i64,
    /// `success`, `failure` or `cancelled`.
    pub outcome: Outcome,
    /// How long it took, in words.
    pub duration: Option<String>,
    /// The statement, when it was recorded.
    pub statement: Option<String>,
    /// What was done (`query.executed`), shown when there is no statement.
    pub action: String,
}

/// The history entry of an activity event.
#[must_use]
pub fn history_entry(event: &ActivityEvent) -> HistoryEntry {
    HistoryEntry {
        id: event.id.to_string(),
        occurred_at: event.occurred_at,
        outcome: event.outcome,
        duration: event.duration_ms.map(format_duration),
        statement: event
            .details
            .get("statement")
            .and_then(|s| s.as_str())
            .map(str::to_owned),
        action: event.action.clone(),
    }
}

/// The methods of this module, or `None` for a method it does not have.
pub async fn dispatch(
    core: &Arc<Core>,
    method: &str,
    request: &str,
) -> Option<Result<Value, CallError>> {
    Some(match method {
        "query_run" => run(core, request).await,
        "query_cancel" => cancel(core, request).await,
        "query_forget" => forget(core, request),
        "query_copy" => copy(core, request),
        "query_cell" => cell(core, request),
        "query_export" => export(core, request).await,
        "query_history" => history(core, request).await,
        "saved_query_check" => saved_query_check(request),
        "saved_query_save" => saved_query_save(core, request).await,
        "delete_query" => delete_query(core, request).await,
        _ => return None,
    })
}

async fn run(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let Run {
        session_id,
        text,
        doc,
        offset,
        confirmed,
    } = decode_required(request)?;
    let view = core
        .runs
        .run(
            &core.services,
            RunRequest {
                session_id,
                text,
                doc,
                offset,
                confirmed,
            },
        )
        .await;
    encode(view)
}

async fn cancel(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let SessionId { session_id } = decode_required(request)?;
    core.services.cancel(&session_id).await?;
    Ok(Value::Null)
}

fn forget(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let RunId { run_id } = decode_required(request)?;
    core.runs.forget(run_id);
    Ok(Value::Null)
}

fn copy(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let Copy {
        run_id,
        result,
        rows,
    } = decode_required(request)?;
    let text = core.runs.copy(run_id, result, rows.as_deref())?;
    Ok(json!({ "text": text }))
}

fn cell(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let CellAt {
        run_id,
        result,
        row,
        column,
    } = decode_required(request)?;
    let text = core.runs.cell(run_id, result, row, column)?;
    Ok(json!({ "text": text }))
}

async fn export(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let Export {
        run_id,
        result,
        format,
        path,
        objects,
    } = decode_required(request)?;
    let runs = Arc::clone(core);
    blocking(core, move |services| {
        runs.runs
            .export(services, run_id, result, format, &path, objects)
    })
    .await
}

async fn history(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let History {
        connection_id,
        limit,
    } = decode_required(request)?;
    blocking(core, move |services| {
        let page = services.query_history(&connection_id, limit.unwrap_or(200).min(1000))?;
        Ok(page.events.iter().map(history_entry).collect::<Vec<_>>())
    })
    .await
}

fn saved_query_check(request: &str) -> Result<Value, CallError> {
    let FormOnly { form } = decode_required(request)?;
    encode(json!({ "issues": check_saved_query(&form) }))
}

async fn saved_query_save(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let SaveQuery {
        id,
        form,
        connection_id,
        database,
    } = decode_required(request)?;
    let issues = check_saved_query(&form);
    if !issues.is_empty() {
        return Ok(json!({ "outcome": "invalid", "issues": issues }));
    }
    let input = to_saved_query_input(&form, connection_id, database);
    let saved = blocking(core, move |services| match id {
        Some(id) => services.update_query(&id, &input),
        None => services.create_query(&input),
    })
    .await?;
    Ok(json!({ "outcome": "saved", "query": saved }))
}

async fn delete_query(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let ById { id } = decode_required(request)?;
    blocking(core, move |services| services.delete_query(&id)).await
}
