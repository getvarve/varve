//! What the query screen shows of a run, shared by every native interface:
//! cell text, result sets ready to draw, exports, the editor range of an
//! error, what became of a failed run's statements, the destructive
//! statement labels and the save-query form.
//!
//! Ported from the Vue app: `lib/values.ts`, `lib/exportResult.ts`,
//! `lib/errorPosition.ts`, `lib/partialRun.ts`, `lib/destructive.ts` and
//! `lib/queryForm.ts`. Offsets into editor text are UTF-16 code units, the
//! unit `NSString` and the web editors use.

use serde::Serialize;
use varve_core::Engine;
use varve_driver::{Column, Durability, ExecOutput, PartialOutput, StatementResult, Value};

use crate::connection_form::FormIssue;

/// Bytes shown in a grid cell before the preview is cut.
pub const BYTES_PREVIEW: usize = 32;
/// Characters shown in a grid cell for JSON, arrays and long text.
pub const TEXT_PREVIEW: usize = 200;
/// Marker text the backend puts in place of entries too large to send
/// (`crates/driver-redis` oversized.rs).
pub const OVERSIZED_MARK: &str = "(too large to show";

/// True for a placeholder sent instead of a value too large to read. It is
/// not data: it is shown muted and never copied, edited or exported.
#[must_use]
pub fn is_placeholder(value: &Value) -> bool {
    matches!(value, Value::Other(text) if text.starts_with(OVERSIZED_MARK))
}

/// True for the numeric types (right-aligned, never formula-guarded).
#[must_use]
pub fn is_numeric(value: &Value) -> bool {
    matches!(
        value,
        Value::Int(_) | Value::UInt(_) | Value::Float(_) | Value::Decimal(_)
    )
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// JSON text on one line, without parsing it (JSON strings cannot hold raw
/// line breaks).
fn one_line_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' || ch == '\n' {
            while out.ends_with(char::is_whitespace) {
                out.pop();
            }
            while chars.peek().is_some_and(|c| c.is_whitespace()) {
                chars.next();
            }
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

/// Short single-line text for a grid cell.
#[must_use]
pub fn cell_text(value: &Value) -> String {
    match value {
        Value::Null => "NULL".into(),
        Value::Bytes(bytes) if bytes.len() > BYTES_PREVIEW => format!(
            "\\x{}… ({} bytes)",
            hex(&bytes[..BYTES_PREVIEW]),
            format_count(bytes.len() as u64)
        ),
        Value::Json(json) => cut(&one_line_json(json.as_str()), TEXT_PREVIEW),
        Value::Array(_) => cut(&value.to_plain_text().unwrap_or_default(), TEXT_PREVIEW),
        Value::Text(text) | Value::Other(text) => cut(
            &text.replace("\r\n", " ⏎ ").replace('\n', " ⏎ "),
            TEXT_PREVIEW,
        ),
        other => other.to_plain_text().unwrap_or_else(|| "NULL".into()),
    }
}

/// True for values whose full text does not fit a cell: JSON, arrays,
/// bytes, long or multi-line text.
#[must_use]
pub fn needs_viewer(value: &Value) -> bool {
    if is_placeholder(value) {
        return false;
    }
    match value {
        Value::Json(_) | Value::Array(_) => true,
        Value::Bytes(bytes) => bytes.len() > BYTES_PREVIEW,
        Value::Text(text) | Value::Other(text) => {
            text.chars().count() > TEXT_PREVIEW || text.contains(['\r', '\n'])
        }
        _ => false,
    }
}

/// Full text for the value panel: JSON re-indented as text (numbers kept
/// exact), everything else in full.
#[must_use]
pub fn full_text(value: &Value) -> String {
    match value {
        Value::Json(json) => reindent_json(json.as_str(), "  "),
        Value::Array(_) => reindent_json(&json_text(value), "  "),
        other => other.to_plain_text().unwrap_or_else(|| "NULL".into()),
    }
}

fn json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}

/// The value as JSON text for exports. Numbers stay numbers, exact big
/// integers included; non-finite floats, exact decimals and bytes become
/// strings; JSON documents are embedded as sent.
#[must_use]
pub fn json_text(value: &Value) -> String {
    if is_placeholder(value) {
        return "null".into();
    }
    match value {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::UInt(u) => u.to_string(),
        Value::Float(f) if f.is_finite() => {
            serde_json::to_string(f).unwrap_or_else(|_| f.to_string())
        }
        Value::Float(f) => json_string(if f.is_nan() {
            "NaN"
        } else if *f > 0.0 {
            "Infinity"
        } else {
            "-Infinity"
        }),
        Value::Json(json) => json.as_str().trim().to_owned(),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(json_text).collect::<Vec<_>>().join(",")
        ),
        Value::Bytes(bytes) => json_string(&format!("\\x{}", hex(bytes))),
        other => json_string(&other.to_plain_text().unwrap_or_default()),
    }
}

/// Re-indents JSON text without parsing it into numbers, so big integers
/// and long decimals keep every digit and keys keep their order. Assumes
/// `text` is valid JSON.
#[must_use]
pub fn reindent_json(text: &str, indent: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let newline = |depth: usize| format!("\n{}", indent.repeat(depth));
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match ch {
            c if c.is_whitespace() => {}
            '"' => {
                in_string = true;
                out.push(ch);
            }
            '{' | '[' => {
                let close = if ch == '{' { '}' } else { ']' };
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                if chars.get(j) == Some(&close) {
                    out.push(ch);
                    out.push(close);
                    i = j;
                } else {
                    depth += 1;
                    out.push(ch);
                    out.push_str(&newline(depth));
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                out.push_str(&newline(depth));
                out.push(ch);
            }
            ',' => {
                out.push(',');
                out.push_str(&newline(depth));
            }
            ':' => out.push_str(": "),
            _ => out.push(ch),
        }
        i += 1;
    }
    out
}

/// A count with thousands separators (`12,345`), as the Vue app writes it.
#[must_use]
pub fn format_count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// A duration in a short human form: `38 ms`, `1.50 s`, `12.3 s`,
/// `3 min 12 s`. Rounding happens before the unit is chosen, so a value just
/// under a boundary reads `1.00 s` or `1 min 0 s`, never `1000 ms`.
#[must_use]
pub fn format_duration(ms: u64) -> String {
    if ms < 1000 {
        return format!("{ms} ms");
    }
    let hundredths = (ms + 5) / 10;
    if hundredths < 1000 {
        return format!("{}.{:02} s", hundredths / 100, hundredths % 100);
    }
    let tenths = (ms + 50) / 100;
    if tenths < 600 {
        return format!("{}.{} s", tenths / 10, tenths % 10);
    }
    let seconds = (ms + 500) / 1000;
    format!("{} min {} s", seconds / 60, seconds % 60)
}

/// How a cell is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CellKind {
    /// SQL `NULL`: muted.
    Null,
    /// A value too large to read: muted, never copied.
    Placeholder,
    /// A number: right-aligned.
    Number,
    /// A boolean.
    Bool,
    /// Binary data.
    Bytes,
    /// JSON or an array.
    Json,
    /// Text and every other type.
    Text,
}

/// The kind of `value`.
#[must_use]
pub fn cell_kind(value: &Value) -> CellKind {
    match value {
        Value::Null => CellKind::Null,
        v if is_placeholder(v) => CellKind::Placeholder,
        v if is_numeric(v) => CellKind::Number,
        Value::Bool(_) => CellKind::Bool,
        Value::Bytes(_) => CellKind::Bytes,
        Value::Json(_) | Value::Array(_) => CellKind::Json,
        _ => CellKind::Text,
    }
}

/// One cell, ready to draw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cell {
    /// Its single-line text.
    pub text: String,
    /// How it is drawn.
    pub kind: CellKind,
    /// True when the cell text is not the whole value: the value panel
    /// shows it in full (`query_cell`).
    pub more: bool,
}

/// A cell of `value`.
#[must_use]
pub fn cell(value: &Value) -> Cell {
    Cell {
        text: cell_text(value),
        kind: cell_kind(value),
        more: needs_viewer(value),
    }
}

/// A result set or command result, ready to draw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ResultView {
    /// Rows.
    #[serde(rename_all = "camelCase")]
    Rows {
        /// Columns, in order.
        columns: Vec<Column>,
        /// Rows of cells.
        rows: Vec<Vec<Cell>>,
        /// More rows existed than were kept.
        truncated: bool,
    },
    /// A statement without rows.
    #[serde(rename_all = "camelCase")]
    Command {
        /// Command tag (`UPDATE 3`).
        tag: String,
        /// Rows affected, when the engine reports it.
        rows_affected: Option<u64>,
    },
}

/// The view of one result.
#[must_use]
pub fn result_view(result: &StatementResult) -> ResultView {
    match result {
        StatementResult::Rows {
            columns,
            rows,
            truncated,
        } => ResultView::Rows {
            columns: columns.clone(),
            rows: rows
                .iter()
                .map(|row| row.iter().map(cell).collect())
                .collect(),
            truncated: *truncated,
        },
        StatementResult::Command { tag, rows_affected } => ResultView::Command {
            tag: tag.clone(),
            rows_affected: *rows_affected,
        },
    }
}

/// The output a failed run shows: what its completed statements produced.
#[must_use]
pub fn partial_as_output(partial: Option<&PartialOutput>) -> Option<ExecOutput> {
    partial.map(|partial| ExecOutput {
        results: partial.results.clone(),
        notices: partial.notices.clone(),
        elapsed_ms: partial.elapsed_ms,
    })
}

/// What a run opens on: the index of its first result with rows when it
/// did not fail, otherwise the message log (`None`).
#[must_use]
pub fn default_choice(results: &[StatementResult], failed: bool) -> Option<usize> {
    if failed {
        return None;
    }
    results
        .iter()
        .position(|r| matches!(r, StatementResult::Rows { .. }))
}

fn plural<'a>(count: usize, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 { one } else { many }
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// Sentences that say which statements of a failed run completed and what
/// became of their changes (statement numbers are 1-based for people).
/// `engine` decides what can still be done with an open transaction: after
/// an error PostgreSQL has aborted it, so it can only be rolled back.
#[must_use]
pub fn describe_partial(partial: &PartialOutput, engine: Engine) -> Vec<String> {
    let (one, many) = if engine == Engine::Redis {
        ("command", "commands")
    } else {
        ("statement", "statements")
    };
    let (one_cap, many_cap) = (capitalized(one), capitalized(many));
    let Some(done) = partial.failed_statement else {
        return vec![format!(
            "The results above came from {many} before the failure; which {one} failed is not known, so nothing is said about their changes."
        )];
    };
    if done == 0 {
        return vec![if partial.results.is_empty() {
            format!("No {one} completed before the failure.")
        } else {
            format!("The first {one} sent these results before it failed.")
        }];
    }
    let mut lines = vec![if done == 1 {
        format!("{one_cap} 1 completed before the failure.")
    } else {
        format!("{many_cap} 1 to {done} completed before the failure.")
    }];
    let count = |d: Durability| partial.completed.iter().filter(|c| **c == d).count();
    let committed = count(Durability::Committed);
    let open = count(Durability::InTransaction);
    let rolled_back = count(Durability::RolledBack);
    let unknown = count(Durability::Unknown);
    let failed = count(Durability::Failed);
    if committed == partial.completed.len() {
        lines.push(
            if done == 1 {
                "Its changes are committed."
            } else {
                "Their changes are committed."
            }
            .into(),
        );
        return lines;
    }
    if committed > 0 {
        let what = plural(committed, "is", "are");
        lines.push(format!(
            "{committed} {} {what} committed.",
            plural(committed, one, many)
        ));
    }
    if open > 0 {
        let what = match engine {
            Engine::Postgres => {
                "the error aborted that transaction, so it can only be rolled back."
            }
            Engine::Redis => "they are queued until EXEC, or DISCARD drops them.",
            _ => "commit or roll it back.",
        };
        let place = if engine == Engine::Redis {
            "in the MULTI block that is still open"
        } else {
            "in the transaction that is still open"
        };
        lines.push(format!(
            "{open} {} ran {place}: {what}",
            plural(open, one, many)
        ));
    }
    if rolled_back > 0 {
        lines.push(format!(
            "{rolled_back} {} {} rolled back.",
            plural(rolled_back, one, many),
            plural(rolled_back, "was", "were")
        ));
    }
    if failed > 0 {
        lines.push(format!(
            "{failed} {} failed inside EXEC and changed nothing.",
            plural(failed, "command", "commands")
        ));
    }
    if unknown > 0 {
        lines.push(format!(
            "For {unknown} {} it is not known whether the changes were committed.",
            plural(unknown, one, many)
        ));
    }
    lines
}

/// Where a driver error points in the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorMark {
    /// Start, in UTF-16 units of the editor text.
    pub from: usize,
    /// End (exclusive), at least one unit after `from` when the text allows.
    pub to: usize,
    /// 1-based line.
    pub line: usize,
    /// 1-based column, in UTF-16 units.
    pub column: usize,
}

/// The UTF-16 offset in `text` of the 1-based character `position`.
#[must_use]
pub fn char_position_to_offset(text: &str, position: u32) -> usize {
    let mut offset = 0;
    for (index, ch) in (1u32..).zip(text.chars()) {
        if index >= position {
            return offset;
        }
        offset += ch.len_utf16();
    }
    offset
}

fn token_unit(unit: u16) -> bool {
    u8::try_from(unit)
        .is_ok_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'.' | b'"'))
}

/// The editor range of an error position. `position` is a 1-based
/// character offset in the submitted `text`, which started at UTF-16
/// `offset` of `doc` (the whole editor text when the run started). The mark
/// covers the token at the position, at least one unit.
#[must_use]
pub fn error_mark(
    position: Option<u32>,
    doc: &str,
    text: &str,
    offset: usize,
) -> Option<ErrorMark> {
    let position = position.filter(|p| *p >= 1)?;
    let units: Vec<u16> = doc.encode_utf16().collect();
    let len = units.len();
    let from = (offset + char_position_to_offset(text, position)).min(len);
    let mut to = from;
    while to < len && token_unit(units[to]) {
        to += 1;
    }
    to = to.max((from + 1).min(len));
    let before = &units[..from];
    let newline = u16::from(b'\n');
    let line = before.iter().filter(|u| **u == newline).count() + 1;
    let line_start = before
        .iter()
        .rposition(|u| *u == newline)
        .map_or(0, |i| i + 1);
    Some(ErrorMark {
        from,
        to,
        line,
        column: from - line_start + 1,
    })
}

/// A destructive statement kind with how often it occurs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatementCount {
    /// Readable kind (`DELETE without WHERE`).
    pub label: String,
    /// How many.
    pub count: usize,
}

fn statement_label(kind: &str) -> &str {
    match kind {
        "UpdateAll" => "UPDATE without WHERE",
        "DeleteAll" => "DELETE without WHERE",
        "AlterDrop" => "ALTER ... DROP",
        "Drop" => "DROP",
        "Truncate" => "TRUNCATE",
        "Delete" => "DELETE",
        "Update" => "UPDATE",
        "Insert" => "INSERT",
        "Merge" => "MERGE",
        "Ddl" => "DDL",
        "Grant" => "GRANT or REVOKE",
        "Select" => "SELECT",
        "Transaction" => "transaction control",
        "Explain" => "EXPLAIN",
        "Session" => "session setting",
        "Call" => "CALL",
        "Copy" => "COPY",
        "Maintenance" => "maintenance (VACUUM, ANALYZE, ...)",
        "Other" => "other statement",
        "AlterDatabase" => {
            "ALTER DATABASE (the database's default collation, changed and set back)"
        }
        other => other,
    }
}

/// Readable statement kinds with counts, in first-seen order. SQL kinds
/// come as Rust names (`DeleteAll`), Redis kinds as command names
/// (`FLUSHALL`).
#[must_use]
pub fn describe_statements(statements: &[String]) -> Vec<StatementCount> {
    let mut out: Vec<StatementCount> = Vec::new();
    for kind in statements {
        let label = statement_label(kind);
        match out.iter_mut().find(|o| o.label == label) {
            Some(hit) => hit.count += 1,
            None => out.push(StatementCount {
                label: label.to_owned(),
                count: 1,
            }),
        }
    }
    out
}

/// Characters that make a spreadsheet read a cell as a formula.
fn formula_start(text: &str) -> bool {
    text.starts_with(['=', '+', '-', '@', '\t', '\r'])
}

/// Stops spreadsheet formula injection: text that starts with `=`, `+`,
/// `-`, `@`, a tab or a carriage return gets a leading apostrophe.
#[must_use]
pub fn neutralize_formula(text: &str) -> String {
    if formula_start(text) {
        format!("'{text}")
    } else {
        text.to_owned()
    }
}

/// Plain text for an export: a placeholder (also inside an array) is NULL.
#[must_use]
pub fn export_text(value: &Value) -> Option<String> {
    if is_placeholder(value) {
        return None;
    }
    if let Value::Array(items) = value {
        let parts: Vec<String> = items
            .iter()
            .map(|item| export_text(item).unwrap_or_else(|| "NULL".into()))
            .collect();
        return Some(format!("{{{}}}", parts.join(",")));
    }
    value.to_plain_text()
}

/// Quotes a CSV field holding a separator, a quote, a line break or edge
/// spaces (RFC 4180).
#[must_use]
pub fn quote_csv(text: &str) -> String {
    if text.contains([',', '"', '\r', '\n']) || text != text.trim() {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

/// One CSV cell: NULL and placeholders become an empty field.
#[must_use]
pub fn csv_cell(value: &Value) -> String {
    match export_text(value) {
        None => String::new(),
        Some(text) if is_numeric(value) => quote_csv(&text),
        Some(text) => quote_csv(&neutralize_formula(&text)),
    }
}

/// CSV with a header row and CRLF line ends.
#[must_use]
pub fn to_csv(columns: &[Column], rows: &[Vec<Value>]) -> String {
    let mut lines = vec![
        columns
            .iter()
            .map(|c| quote_csv(&neutralize_formula(&c.name)))
            .collect::<Vec<_>>()
            .join(","),
    ];
    lines.extend(
        rows.iter()
            .map(|row| row.iter().map(csv_cell).collect::<Vec<_>>().join(",")),
    );
    format!("{}\r\n", lines.join("\r\n"))
}

/// Unique keys for the JSON objects: a repeated column name gets `_2`, `_3`.
#[must_use]
pub fn unique_column_keys(columns: &[Column]) -> Vec<String> {
    let mut used = std::collections::HashSet::new();
    columns
        .iter()
        .map(|c| {
            let mut key = c.name.clone();
            let mut n = 2;
            while used.contains(&key) {
                key = format!("{}_{n}", c.name);
                n += 1;
            }
            used.insert(key.clone());
            key
        })
        .collect()
}

/// A JSON array with one object per row, values written exactly.
#[must_use]
pub fn to_json(columns: &[Column], rows: &[Vec<Value>]) -> String {
    let keys: Vec<String> = unique_column_keys(columns)
        .iter()
        .map(|k| json_string(k))
        .collect();
    if rows.is_empty() {
        return "[]\n".into();
    }
    let objects: Vec<String> = rows
        .iter()
        .map(|row| {
            let fields: Vec<String> = keys
                .iter()
                .enumerate()
                .map(|(i, key)| {
                    let value = row.get(i).map_or_else(|| "null".into(), json_text);
                    format!("    {key}: {value}")
                })
                .collect();
            if fields.is_empty() {
                "  {}".into()
            } else {
                format!("  {{\n{}\n  }}", fields.join(",\n"))
            }
        })
        .collect();
    format!("[\n{}\n]\n", objects.join(",\n"))
}

/// Tab separated text of rows, for the clipboard. Placeholders copy as
/// empty fields; tabs and line breaks inside a value become one space.
#[must_use]
pub fn to_tsv(rows: &[&[Value]]) -> String {
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|v| {
                    let text = export_text(v).unwrap_or_default();
                    let mut out = String::with_capacity(text.len());
                    let mut gap = false;
                    for ch in text.chars() {
                        if matches!(ch, '\t' | '\r' | '\n') {
                            if !gap {
                                out.push(' ');
                            }
                            gap = true;
                        } else {
                            out.push(ch);
                            gap = false;
                        }
                    }
                    out
                })
                .collect::<Vec<_>>()
                .join("\t")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Cells left out of an export because they were placeholders.
#[must_use]
pub fn count_placeholders(rows: &[Vec<Value>]) -> usize {
    fn visit(value: &Value) -> usize {
        match value {
            v if is_placeholder(v) => 1,
            Value::Array(items) => items.iter().map(visit).sum(),
            _ => 0,
        }
    }
    rows.iter().flatten().map(visit).sum()
}

/// An export format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    /// RFC 4180 CSV.
    Csv,
    /// A JSON array of objects.
    Json,
}

/// A warning with a title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Warning {
    /// A few words.
    pub title: String,
    /// What happened and what to do.
    pub message: String,
}

/// The warning after an export that left out placeholder cells.
#[must_use]
pub fn placeholder_notice(count: usize, format: ExportFormat) -> Option<Warning> {
    if count == 0 {
        return None;
    }
    let cells = if count == 1 {
        "1 cell was".to_owned()
    } else {
        format!("{} cells were", format_count(count as u64))
    };
    let (it, place) = if count == 1 {
        ("It was", "its place")
    } else {
        ("They were", "their place")
    };
    let empty = match format {
        ExportFormat::Csv => "an empty field",
        ExportFormat::Json => "null",
    };
    Some(Warning {
        title: format!("{cells} left out of the export"),
        message: format!(
            "{it} too large to load, so the file has {empty} in {place}. Read such values in the console."
        ),
    })
}

/// The save-query form.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SavedQueryForm {
    /// Name.
    pub name: String,
    /// Folder id, empty for none.
    pub folder_id: String,
    /// Comma separated tags.
    pub tags: String,
    /// The SQL.
    pub sql: String,
}

const MAX_SQL_BYTES: usize = 1_048_576;

/// The issues of a save-query form; mirrors `validate_query` in
/// `crates/records/src/repo.rs`.
#[must_use]
pub fn check_saved_query(form: &SavedQueryForm) -> Vec<FormIssue> {
    let mut issues = Vec::new();
    let name = form.name.trim();
    if name.is_empty() {
        issues.push(FormIssue {
            field: "name",
            message: "A saved query needs a name.".into(),
        });
    } else if name.chars().count() > 200 {
        issues.push(FormIssue {
            field: "name",
            message: "Saved query names can be at most 200 characters.".into(),
        });
    }
    if form.sql.trim().is_empty() {
        issues.push(FormIssue {
            field: "sql",
            message: "A saved query needs some SQL.".into(),
        });
    } else if form.sql.len() > MAX_SQL_BYTES {
        issues.push(FormIssue {
            field: "sql",
            message: "Saved queries can be at most 1 MB.".into(),
        });
    }
    issues
}

/// Comma separated tags, trimmed, without empties or repeats, sorted (as
/// the server stores them).
#[must_use]
pub fn parse_tags(text: &str) -> Vec<String> {
    let mut tags: Vec<String> = text
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect();
    tags.sort();
    tags.dedup();
    tags
}

/// The record input of a save-query form.
#[must_use]
pub fn to_saved_query_input(
    form: &SavedQueryForm,
    connection_id: Option<String>,
    database: Option<String>,
) -> varve_records::SavedQueryInput {
    varve_records::SavedQueryInput {
        folder_id: (!form.folder_id.is_empty()).then(|| form.folder_id.clone()),
        connection_id,
        database,
        name: form.name.trim().to_owned(),
        sql: form.sql.clone(),
        tags: parse_tags(&form.tags),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use varve_driver::JsonText;

    fn col(name: &str) -> Column {
        Column {
            name: name.into(),
            type_name: "text".into(),
        }
    }

    fn placeholder() -> Value {
        Value::Other("(too large to show: 9000000 bytes)".into())
    }

    #[test]
    fn cell_text_cuts_and_flattens() {
        assert_eq!(cell_text(&Value::Null), "NULL");
        assert_eq!(cell_text(&Value::Text("a\nb\r\nc".into())), "a ⏎ b ⏎ c");
        let long = "x".repeat(250);
        assert_eq!(cell_text(&Value::Text(long)).chars().count(), 201);
        let bytes = Value::Bytes(vec![0xab; 40]);
        assert_eq!(
            cell_text(&bytes),
            format!("\\x{}… (40 bytes)", "ab".repeat(32))
        );
        assert_eq!(cell_text(&Value::Bytes(vec![1, 2])), "\\x0102");
        let json = Value::Json(
            JsonText::parse("{\n  \"a\": 1,\n  \"b\": [2]\n}").unwrap_or_else(|| panic!()),
        );
        assert_eq!(cell_text(&json), "{ \"a\": 1, \"b\": [2] }");
        assert_eq!(cell_text(&Value::Float(0.1)), "0.1");
        assert_eq!(
            cell_text(&Value::Array(vec![Value::Int(1), Value::Null])),
            "{1,NULL}"
        );
    }

    #[test]
    fn needs_viewer_only_for_what_a_cell_cannot_hold() {
        assert!(needs_viewer(&Value::Text("a\nb".into())));
        assert!(!needs_viewer(&Value::Text("short".into())));
        assert!(needs_viewer(&Value::Array(vec![])));
        assert!(!needs_viewer(&placeholder()));
        assert!(needs_viewer(&Value::Bytes(vec![0; 33])));
        assert!(!needs_viewer(&Value::Int(5)));
    }

    #[test]
    fn json_is_reindented_without_touching_numbers() {
        assert_eq!(
            reindent_json(
                "{\"a\":12345678901234567890,\"b\":[],\"c\":{\"d\":\"x, y\"}}",
                "  "
            ),
            "{\n  \"a\": 12345678901234567890,\n  \"b\": [],\n  \"c\": {\n    \"d\": \"x, y\"\n  }\n}"
        );
    }

    #[test]
    fn json_text_keeps_exact_values() {
        assert_eq!(json_text(&Value::Int(i64::MAX)), "9223372036854775807");
        assert_eq!(json_text(&Value::Float(f64::NAN)), "\"NaN\"");
        assert_eq!(json_text(&Value::Float(f64::NEG_INFINITY)), "\"-Infinity\"");
        assert_eq!(json_text(&Value::Decimal("1.50".into())), "\"1.50\"");
        assert_eq!(json_text(&Value::Bytes(vec![255])), "\"\\\\xff\"");
        assert_eq!(json_text(&placeholder()), "null");
    }

    #[test]
    fn counts_and_durations_read_like_the_vue_app() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(1234567), "1,234,567");
        assert_eq!(format_duration(38), "38 ms");
        assert_eq!(format_duration(999), "999 ms");
        assert_eq!(format_duration(1500), "1.50 s");
        assert_eq!(format_duration(9_996), "10.0 s");
        assert_eq!(format_duration(12_340), "12.3 s");
        assert_eq!(format_duration(59_960), "1 min 0 s");
        assert_eq!(format_duration(192_000), "3 min 12 s");
    }

    #[test]
    fn cells_carry_their_kind() {
        assert_eq!(cell_kind(&Value::Null), CellKind::Null);
        assert_eq!(cell_kind(&placeholder()), CellKind::Placeholder);
        assert_eq!(cell_kind(&Value::Decimal("1".into())), CellKind::Number);
        assert_eq!(cell_kind(&Value::Uuid("u".into())), CellKind::Text);
        assert!(cell(&Value::Text("a\nb".into())).more);
    }

    fn partial(failed: Option<u32>, completed: Vec<Durability>, results: usize) -> PartialOutput {
        PartialOutput {
            results: (0..results)
                .map(|_| StatementResult::Command {
                    tag: "OK".into(),
                    rows_affected: None,
                })
                .collect(),
            notices: Vec::new(),
            elapsed_ms: 3,
            failed_statement: failed,
            completed,
        }
    }

    #[test]
    fn a_partial_run_says_what_completed() {
        assert_eq!(
            describe_partial(&partial(Some(0), vec![], 0), Engine::Postgres),
            ["No statement completed before the failure."]
        );
        assert_eq!(
            describe_partial(&partial(Some(0), vec![], 1), Engine::Redis),
            ["The first command sent these results before it failed."]
        );
        assert_eq!(
            describe_partial(
                &partial(Some(1), vec![Durability::Committed], 1),
                Engine::Mysql
            ),
            [
                "Statement 1 completed before the failure.",
                "Its changes are committed."
            ]
        );
        assert_eq!(
            describe_partial(
                &partial(
                    Some(4),
                    vec![
                        Durability::Committed,
                        Durability::InTransaction,
                        Durability::InTransaction,
                        Durability::Unknown
                    ],
                    4
                ),
                Engine::Postgres
            ),
            [
                "Statements 1 to 4 completed before the failure.",
                "1 statement is committed.",
                "2 statements ran in the transaction that is still open: the error aborted that transaction, so it can only be rolled back.",
                "For 1 statement it is not known whether the changes were committed."
            ]
        );
        assert_eq!(
            describe_partial(
                &partial(Some(2), vec![Durability::RolledBack, Durability::Failed], 2),
                Engine::Redis
            ),
            [
                "Commands 1 to 2 completed before the failure.",
                "1 command was rolled back.",
                "1 command failed inside EXEC and changed nothing."
            ]
        );
        assert!(
            describe_partial(&partial(None, vec![], 1), Engine::Mysql)[0]
                .starts_with("The results above")
        );
    }

    #[test]
    fn an_error_mark_covers_the_token_in_utf16_units() {
        let doc = "-- é\nSELECT * FROM missing_table;";
        // The run sent only the second line, which starts at UTF-16 unit 5.
        let text = "SELECT * FROM missing_table;";
        let mark = error_mark(Some(15), doc, text, 5).unwrap_or_else(|| panic!());
        assert_eq!(
            mark,
            ErrorMark {
                from: 19,
                to: 32,
                line: 2,
                column: 15
            }
        );
        assert_eq!(error_mark(None, doc, text, 5), None);
        assert_eq!(error_mark(Some(0), doc, text, 5), None);
        // Past the end: one unit before the end at least.
        let end = error_mark(Some(999), "ab", "ab", 0).unwrap_or_else(|| panic!());
        assert_eq!((end.from, end.to), (2, 2));
        // A character outside the BMP counts as two units.
        assert_eq!(char_position_to_offset("😀x", 2), 2);
    }

    #[test]
    fn destructive_statements_are_counted_in_words() {
        let kinds = ["DeleteAll", "Drop", "DeleteAll", "FLUSHALL"].map(String::from);
        assert_eq!(
            describe_statements(&kinds),
            [
                StatementCount {
                    label: "DELETE without WHERE".into(),
                    count: 2
                },
                StatementCount {
                    label: "DROP".into(),
                    count: 1
                },
                StatementCount {
                    label: "FLUSHALL".into(),
                    count: 1
                },
            ]
        );
    }

    #[test]
    fn csv_guards_formulas_and_quotes_fields() {
        let rows = vec![
            vec![Value::Text("=SUM(A1)".into()), Value::Int(-5), Value::Null],
            vec![
                Value::Text("a,\"b\"".into()),
                Value::Float(1.5),
                placeholder(),
            ],
            vec![
                Value::Text(" edge".into()),
                Value::Array(vec![placeholder(), Value::Int(1)]),
                Value::Bool(true),
            ],
        ];
        assert_eq!(
            to_csv(&[col("-x"), col("n"), col("z")], &rows),
            "'-x,n,z\r\n'=SUM(A1),-5,\r\n\"a,\"\"b\"\"\",1.5,\r\n\" edge\",\"{NULL,1}\",true\r\n"
        );
        assert_eq!(count_placeholders(&rows), 2);
    }

    #[test]
    fn json_export_writes_unique_keys_and_exact_values() {
        let rows = vec![vec![Value::Int(1), Value::Text("a".into()), placeholder()]];
        assert_eq!(
            to_json(&[col("id"), col("id"), col("big")], &rows),
            "[\n  {\n    \"id\": 1,\n    \"id_2\": \"a\",\n    \"big\": null\n  }\n]\n"
        );
        assert_eq!(to_json(&[col("a")], &[]), "[]\n");
    }

    #[test]
    fn tsv_flattens_tabs_and_breaks() {
        let row = [Value::Text("a\tb\r\nc".into()), Value::Null, placeholder()];
        assert_eq!(to_tsv(&[&row[..], &[Value::Int(2)][..]]), "a b c\t\t\n2");
    }

    #[test]
    fn placeholder_notice_names_the_count_and_format() {
        assert_eq!(placeholder_notice(0, ExportFormat::Csv), None);
        let one = placeholder_notice(1, ExportFormat::Csv).unwrap_or_else(|| panic!());
        assert_eq!(one.title, "1 cell was left out of the export");
        assert!(
            one.message.starts_with(
                "It was too large to load, so the file has an empty field in its place."
            )
        );
        let many = placeholder_notice(1200, ExportFormat::Json).unwrap_or_else(|| panic!());
        assert_eq!(many.title, "1,200 cells were left out of the export");
        assert!(many.message.contains("has null in their place"));
    }

    #[test]
    fn the_save_form_mirrors_the_record_rules() {
        let issues = check_saved_query(&SavedQueryForm::default());
        assert_eq!(
            issues.iter().map(|i| i.field).collect::<Vec<_>>(),
            ["name", "sql"]
        );
        let long = SavedQueryForm {
            name: "n".repeat(201),
            sql: "x".repeat(MAX_SQL_BYTES + 1),
            ..SavedQueryForm::default()
        };
        let messages: Vec<String> = check_saved_query(&long)
            .into_iter()
            .map(|i| i.message)
            .collect();
        assert_eq!(
            messages,
            [
                "Saved query names can be at most 200 characters.",
                "Saved queries can be at most 1 MB."
            ]
        );
        assert_eq!(parse_tags(" b, a ,, b "), ["a", "b"]);
        let input = to_saved_query_input(
            &SavedQueryForm {
                name: "  Orders ".into(),
                folder_id: String::new(),
                tags: "x".into(),
                sql: "SELECT 1".into(),
            },
            Some("c1".into()),
            None,
        );
        assert_eq!(input.name, "Orders");
        assert_eq!(input.folder_id, None);
        assert_eq!(input.tags, ["x"]);
    }

    #[test]
    fn a_run_opens_on_rows_unless_it_failed() {
        let rows = StatementResult::Rows {
            columns: vec![col("a")],
            rows: vec![],
            truncated: false,
        };
        let command = StatementResult::Command {
            tag: "OK".into(),
            rows_affected: None,
        };
        assert_eq!(
            default_choice(&[command.clone(), rows.clone()], false),
            Some(1)
        );
        assert_eq!(default_choice(&[rows], true), None);
        assert_eq!(default_choice(&[command], false), None);
    }
}
