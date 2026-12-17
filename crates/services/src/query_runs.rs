//! Runs of the query screen: run a script on a session and return what to
//! show, and keep each run's output so an export, a copy or the value panel
//! reads the values exactly as the server sent them.
//!
//! The Vue app kept the output in the web view (`useTabs.ts` `runQuery`
//! with `runWithConfirmation`); a native interface only draws, so the
//! values stay here.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use varve_driver::{ErrorKind, ExecOutput, Notice, StatementResult, Value};
use varve_records::Environment;

use crate::commands::{CmdError, ExportRecord, Services};
use crate::present::{PresentedError, present_error};
use crate::query_view::{
    ErrorMark, ExportFormat, ResultView, StatementCount, Warning, count_placeholders,
    default_choice, describe_partial, describe_statements, error_mark, format_duration, full_text,
    partial_as_output, placeholder_notice, result_view, to_csv, to_json, to_tsv,
};
use crate::sessions::SessionError;

/// How many runs are kept for export and copy. Each tab shows one run; a
/// run that is replaced is forgotten by the interface, these are a bound
/// for runs it never forgets.
const KEPT_RUNS: usize = 64;

/// What the interface asks to run.
#[derive(Debug, Clone)]
pub struct RunRequest {
    /// The session.
    pub session_id: String,
    /// The text sent: the selection, else the whole editor.
    pub text: String,
    /// The whole editor text when the run started.
    pub doc: String,
    /// Where `text` starts in `doc`, in UTF-16 units.
    pub offset: usize,
    /// The user confirmed the destructive statements.
    pub confirmed: bool,
}

/// What a run shows.
#[derive(Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum RunView {
    /// The script ran.
    #[serde(rename_all = "camelCase")]
    Done {
        /// Id for export, copy and the value panel.
        run_id: u64,
        /// The results, in order.
        results: Vec<ResultView>,
        /// Notices and warnings.
        notices: Vec<Notice>,
        /// Wall time, in milliseconds.
        elapsed_ms: u64,
        /// Wall time in words (`1.50 s`).
        elapsed: String,
        /// The result to open on (an index into `results`), or `None` for
        /// the messages.
        open_result: Option<usize>,
    },
    /// The script failed; the statements before the failing one may have
    /// run, and their results are here.
    #[serde(rename_all = "camelCase")]
    Failed {
        /// Id for export and copy of the partial results, when there are any.
        run_id: Option<u64>,
        /// What to show for the error.
        error: PresentedError,
        /// Where the error points in the editor.
        mark: Option<ErrorMark>,
        /// Results of the statements that completed.
        results: Vec<ResultView>,
        /// Notices sent before the failure.
        notices: Vec<Notice>,
        /// Sentences on what became of the completed statements.
        partial: Vec<String>,
        /// The session is gone: the tab has to connect again.
        lost: bool,
        /// The user cancelled the run: not an error to show as one.
        cancelled: bool,
    },
    /// The script is destructive on a connection that asks first: run again
    /// with `confirmed` after the user agreed.
    #[serde(rename_all = "camelCase")]
    Confirm {
        /// The connection's name, which production asks to type.
        connection_name: String,
        /// The connection's environment.
        environment: Environment,
        /// The destructive statements, in words.
        statements: Vec<StatementCount>,
        /// The user types the connection name before Run is enabled.
        typed_name: bool,
    },
}

/// A kept run.
struct Kept {
    id: u64,
    connection_id: String,
    output: ExecOutput,
}

/// The kept runs.
#[derive(Default)]
pub struct QueryRuns {
    runs: Mutex<VecDeque<Kept>>,
    next: AtomicU64,
}

impl std::fmt::Debug for QueryRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("QueryRuns")
    }
}

/// True when the session of a failed call is gone.
#[must_use]
pub fn is_lost_session(error: &CmdError) -> bool {
    match error {
        CmdError::Session {
            error: SessionError::NotFound { .. },
        } => true,
        CmdError::Session {
            error: SessionError::Driver { error },
        } => error.kind == ErrorKind::ConnectionLost,
        _ => false,
    }
}

fn no_run() -> CmdError {
    CmdError::NotFound {
        message: "That result is no longer kept. Run the query again.".into(),
    }
}

fn no_result() -> CmdError {
    CmdError::NotFound {
        message: "That result set does not exist.".into(),
    }
}

/// An export that was written.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Exported {
    /// Bytes written.
    pub bytes: u64,
    /// Rows written.
    pub rows: u64,
    /// Cells left out, when there were any.
    pub warning: Option<Warning>,
}

impl QueryRuns {
    fn keep(&self, connection_id: String, output: ExecOutput) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(mut runs) = self.runs.lock() {
            runs.push_back(Kept {
                id,
                connection_id,
                output,
            });
            while runs.len() > KEPT_RUNS {
                runs.pop_front();
            }
        }
        id
    }

    fn with_rows<T>(
        &self,
        run_id: u64,
        result: usize,
        read: impl FnOnce(&Kept, &[varve_driver::Column], &[Vec<Value>]) -> Result<T, CmdError>,
    ) -> Result<T, CmdError> {
        let runs = self.runs.lock().map_err(|_| no_run())?;
        let kept = runs.iter().find(|k| k.id == run_id).ok_or_else(no_run)?;
        match kept.output.results.get(result) {
            Some(StatementResult::Rows { columns, rows, .. }) => read(kept, columns, rows),
            _ => Err(no_result()),
        }
    }

    /// Forgets a run the interface no longer shows.
    pub fn forget(&self, run_id: u64) {
        if let Ok(mut runs) = self.runs.lock() {
            runs.retain(|k| k.id != run_id);
        }
    }

    /// Runs `request` and returns what to show. Every failure is a view:
    /// the interface draws it, nothing is thrown.
    pub async fn run(&self, services: &Services, request: RunRequest) -> RunView {
        let info = match services.sessions.info(&request.session_id) {
            Ok(info) => info,
            Err(error) => return self.failed(error.into(), None, &request),
        };
        match services
            .execute(&request.session_id, &request.text, request.confirmed, None)
            .await
        {
            Ok(output) => {
                let results = output.results.iter().map(result_view).collect();
                let notices = output.notices.clone();
                let elapsed_ms = output.elapsed_ms;
                let open_result = default_choice(&output.results, false);
                RunView::Done {
                    run_id: self.keep(info.connection_id, output),
                    results,
                    notices,
                    elapsed_ms,
                    elapsed: format_duration(elapsed_ms),
                    open_result,
                }
            }
            Err(CmdError::Session {
                error:
                    SessionError::ConfirmationRequired {
                        environment,
                        statements,
                    },
            }) => {
                let connection_name = services
                    .records
                    .connection(&info.connection_id)
                    .map(|p| p.name)
                    .unwrap_or_default();
                RunView::Confirm {
                    connection_name,
                    environment,
                    statements: describe_statements(&statements),
                    typed_name: environment == Environment::Production,
                }
            }
            Err(error) => self.failed(error, Some((info.connection_id, info.engine)), &request),
        }
    }

    fn failed(
        &self,
        error: CmdError,
        session: Option<(String, varve_core::Engine)>,
        request: &RunRequest,
    ) -> RunView {
        let driver = match &error {
            CmdError::Session {
                error: SessionError::Driver { error },
            } => Some(error),
            _ => None,
        };
        let mark = driver
            .and_then(|d| error_mark(d.position, &request.doc, &request.text, request.offset));
        let partial = driver.and_then(|d| d.partial.as_deref());
        let sentences = match (partial, &session) {
            (Some(partial), Some((_, engine))) if partial.has_content() => {
                describe_partial(partial, *engine)
            }
            _ => Vec::new(),
        };
        let output = partial_as_output(partial);
        let results = output
            .as_ref()
            .map(|o| o.results.iter().map(result_view).collect())
            .unwrap_or_default();
        let notices = output
            .as_ref()
            .map(|o| o.notices.clone())
            .unwrap_or_default();
        let presented = present_error(&error);
        let lost = is_lost_session(&error);
        let cancelled = driver.is_some_and(|d| d.kind == ErrorKind::Cancelled);
        let run_id = match (output, session) {
            (Some(output), Some((connection_id, _))) if !output.results.is_empty() => {
                Some(self.keep(connection_id, output))
            }
            _ => None,
        };
        RunView::Failed {
            run_id,
            error: presented,
            mark,
            results,
            notices,
            partial: sentences,
            lost,
            cancelled,
        }
    }

    /// The rows `rows` (all when `None`) of a result as tab separated text.
    ///
    /// # Errors
    /// The run or result is no longer kept.
    pub fn copy(
        &self,
        run_id: u64,
        result: usize,
        rows: Option<&[usize]>,
    ) -> Result<String, CmdError> {
        self.with_rows(run_id, result, |_, _, all| {
            let picked: Vec<&[Value]> = match rows {
                Some(indexes) => indexes
                    .iter()
                    .filter_map(|i| all.get(*i).map(Vec::as_slice))
                    .collect(),
                None => all.iter().map(Vec::as_slice).collect(),
            };
            Ok(to_tsv(&picked))
        })
    }

    /// The full text of one value, for the value panel.
    ///
    /// # Errors
    /// The run, result or cell does not exist.
    pub fn cell(
        &self,
        run_id: u64,
        result: usize,
        row: usize,
        column: usize,
    ) -> Result<String, CmdError> {
        self.with_rows(run_id, result, |_, _, rows| {
            rows.get(row)
                .and_then(|r| r.get(column))
                .map(full_text)
                .ok_or_else(no_result)
        })
    }

    /// Writes a result to `path` and records the export (its file name
    /// only) in the activity log. `objects` names what was exported.
    ///
    /// # Errors
    /// The run is gone, the file cannot be written, or recording fails.
    pub fn export(
        &self,
        services: &Services,
        run_id: u64,
        result: usize,
        format: ExportFormat,
        path: &Path,
        objects: Vec<String>,
    ) -> Result<Exported, CmdError> {
        let (text, rows, left_out, connection_id) =
            self.with_rows(run_id, result, |kept, columns, rows| {
                let text = match format {
                    ExportFormat::Csv => to_csv(columns, rows),
                    ExportFormat::Json => to_json(columns, rows),
                };
                Ok((
                    text,
                    rows.len() as u64,
                    count_placeholders(rows),
                    kept.connection_id.clone(),
                ))
            })?;
        std::fs::write(path, text.as_bytes()).map_err(|error| CmdError::Internal {
            message: format!("The file could not be written: {error}"),
        })?;
        let bytes = text.len() as u64;
        services.record_export(&ExportRecord {
            connection_id: Some(connection_id),
            objects,
            file_name: path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_owned(),
            format: match format {
                ExportFormat::Csv => "csv".into(),
                ExportFormat::Json => "json".into(),
            },
            size_bytes: Some(bytes),
            rows: Some(rows),
        })?;
        Ok(Exported {
            bytes,
            rows,
            warning: placeholder_notice(left_out, format),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use varve_driver::{Column, DriverError};

    fn rows_output() -> ExecOutput {
        ExecOutput {
            results: vec![
                StatementResult::Command {
                    tag: "SET".into(),
                    rows_affected: None,
                },
                StatementResult::Rows {
                    columns: vec![Column {
                        name: "a".into(),
                        type_name: "text".into(),
                    }],
                    rows: vec![
                        vec![Value::Text("x\ty".into())],
                        vec![Value::Text("{\"k\":1}".into())],
                    ],
                    truncated: false,
                },
            ],
            notices: Vec::new(),
            elapsed_ms: 2,
        }
    }

    #[test]
    fn a_kept_run_copies_and_shows_its_values_until_forgotten() {
        let runs = QueryRuns::default();
        let id = runs.keep("c1".into(), rows_output());
        assert_eq!(
            runs.copy(id, 1, None).ok().as_deref(),
            Some("x y\n{\"k\":1}")
        );
        assert_eq!(
            runs.copy(id, 1, Some(&[1, 9])).ok().as_deref(),
            Some("{\"k\":1}")
        );
        assert_eq!(runs.cell(id, 1, 0, 0).ok().as_deref(), Some("x\ty"));
        assert!(matches!(
            runs.copy(id, 0, None),
            Err(CmdError::NotFound { .. })
        ));
        assert!(matches!(
            runs.cell(id, 1, 5, 0),
            Err(CmdError::NotFound { .. })
        ));
        runs.forget(id);
        assert!(matches!(
            runs.copy(id, 1, None),
            Err(CmdError::NotFound { .. })
        ));
    }

    #[test]
    fn only_the_newest_runs_are_kept() {
        let runs = QueryRuns::default();
        let first = runs.keep("c1".into(), rows_output());
        for _ in 0..KEPT_RUNS {
            runs.keep("c1".into(), rows_output());
        }
        assert!(runs.copy(first, 1, None).is_err());
        assert_eq!(runs.runs.lock().map(|r| r.len()).unwrap_or(0), KEPT_RUNS);
    }

    #[test]
    fn a_cancelled_run_says_so() {
        let runs = QueryRuns::default();
        let request = RunRequest {
            session_id: "s".into(),
            text: "SELECT pg_sleep(30)".into(),
            doc: "SELECT pg_sleep(30)".into(),
            offset: 0,
            confirmed: false,
        };
        let view = runs.failed(
            CmdError::Session {
                error: SessionError::Driver {
                    error: DriverError::new(
                        ErrorKind::Cancelled,
                        "canceling statement due to user request",
                    )
                    .with_code("57014"),
                },
            },
            Some(("c1".into(), varve_core::Engine::Postgres)),
            &request,
        );
        assert!(
            matches!(
                view,
                RunView::Failed {
                    cancelled: true,
                    lost: false,
                    ..
                }
            ),
            "{view:?}"
        );
    }

    #[test]
    fn a_lost_session_is_recognised() {
        let lost = CmdError::Session {
            error: SessionError::NotFound {
                session_id: "s".into(),
            },
        };
        assert!(is_lost_session(&lost));
        let dropped = CmdError::Session {
            error: SessionError::Driver {
                error: DriverError::new(ErrorKind::ConnectionLost, "gone"),
            },
        };
        assert!(is_lost_session(&dropped));
        let syntax = CmdError::Session {
            error: SessionError::Driver {
                error: DriverError::new(ErrorKind::Query, "bad"),
            },
        };
        assert!(!is_lost_session(&syntax));
    }

    #[test]
    fn a_failure_marks_the_error_and_keeps_the_partial_results() {
        let runs = QueryRuns::default();
        let mut error = DriverError::new(ErrorKind::Query, "syntax error at or near \"FORM\"");
        error.position = Some(10);
        error.partial = Some(Box::new(varve_driver::PartialOutput {
            results: rows_output().results,
            notices: Vec::new(),
            elapsed_ms: 1,
            failed_statement: Some(1),
            completed: vec![varve_driver::Durability::Committed],
        }));
        let request = RunRequest {
            session_id: "s".into(),
            text: "SELECT 1 FORM t".into(),
            doc: "SELECT 1 FORM t".into(),
            offset: 0,
            confirmed: false,
        };
        let view = runs.failed(
            CmdError::Session {
                error: SessionError::Driver { error },
            },
            Some(("c1".into(), varve_core::Engine::Postgres)),
            &request,
        );
        let RunView::Failed {
            run_id,
            mark,
            results,
            partial,
            lost,
            ..
        } = view
        else {
            panic!("expected a failure");
        };
        assert_eq!(mark.map(|m| (m.from, m.to)), Some((9, 13)));
        assert_eq!(results.len(), 2);
        assert_eq!(
            partial,
            [
                "Statement 1 completed before the failure.",
                "Its changes are committed."
            ]
        );
        assert!(!lost);
        let id = run_id.unwrap_or_else(|| panic!("the partial results are kept"));
        assert!(runs.copy(id, 1, None).is_ok());
    }
}
