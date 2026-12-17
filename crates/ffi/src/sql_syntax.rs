//! The query editor's SQL syntax: the colours of a script and the keyword
//! completion at the cursor (`varve_services::sql_syntax`). Methods of the
//! native apps only: in the Tauri app CodeMirror did this in the web view.

// See `api.rs`: errors are returned as `CallError`.
#![allow(clippy::result_large_err)]

use serde::Deserialize;
use serde_json::{Value, json};
use varve_core::Engine;
use varve_services::sql_syntax::{Dialect, complete, highlight};

use crate::api::{CallError, Failure, decode_required, encode};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Highlight {
    engine: Engine,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Complete {
    engine: Engine,
    text: String,
    /// The cursor, in UTF-16 code units.
    cursor: u32,
    /// The user asked for completion (rather than typing a letter).
    #[serde(default)]
    explicit: bool,
}

/// The methods of this module, or `None` for a method it does not have.
#[must_use]
pub fn dispatch(method: &str, request: &str) -> Option<Result<Value, CallError>> {
    Some(match method {
        "sql_highlight" => sql_highlight(request),
        "sql_complete" => sql_complete(request),
        _ => return None,
    })
}

fn dialect(engine: Engine) -> Result<Dialect, CallError> {
    Dialect::for_engine(engine)
        .ok_or_else(|| Failure::new("badRequest", "Redis has no SQL syntax").into())
}

/// `{"spans": [start, length, style, ...]}`: three numbers per coloured
/// stretch, offsets in UTF-16 code units, style 0 keyword, 1 string,
/// 2 number, 3 comment. Flat, as a script can have thousands.
fn sql_highlight(request: &str) -> Result<Value, CallError> {
    let Highlight { engine, text } = decode_required(request)?;
    let spans: Vec<u32> = highlight(&text, dialect(engine)?)
        .into_iter()
        .flat_map(|span| [span.start, span.length, span.style.code()])
        .collect();
    encode(json!({ "spans": spans }))
}

/// `{"completion": {"from", "to", "words"} | null}`.
fn sql_complete(request: &str) -> Result<Value, CallError> {
    let Complete {
        engine,
        text,
        cursor,
        explicit,
    } = decode_required(request)?;
    encode(json!({ "completion": complete(&text, dialect(engine)?, cursor, explicit) }))
}
