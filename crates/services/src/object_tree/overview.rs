//! The overview of a database or schema: every object in it in one table,
//! with estimated rows, size and comment, sorted and filtered.
//!
//! Moved out of the Vue UI (`packages/ui/src/components/overview/overview.ts`
//! and the listing of `overviewLoader.ts`). The listing stays here, like a
//! query's output in [`crate::query_runs`]: the interface asks for the
//! rows in an order and through a filter, and draws them.

use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use serde::{Deserialize, Serialize};
use varve_catalog::{Capabilities, Container, KindCount, ObjectKind, ObjectSummary};
use varve_core::Engine;

use super::browser::{CatalogSource, ObjectBrowser};
use super::nodes::{ObjNode, display_name, kind_label, object_identity};
use crate::commands::CmdError;

type CmdResult<T> = Result<T, CmdError>;

/// The order kinds are listed in: tables first, then views and
/// materialized views, then the rest.
const KIND_ORDER: &[ObjectKind] = &[
    ObjectKind::Table,
    ObjectKind::PartitionedTable,
    ObjectKind::ForeignTable,
    ObjectKind::View,
    ObjectKind::MaterializedView,
    ObjectKind::Sequence,
    ObjectKind::Function,
    ObjectKind::Procedure,
    ObjectKind::Aggregate,
    ObjectKind::Trigger,
    ObjectKind::Event,
    ObjectKind::EnumType,
    ObjectKind::CompositeType,
    ObjectKind::Domain,
    ObjectKind::RangeType,
    ObjectKind::Collation,
    ObjectKind::Operator,
    ObjectKind::Package,
    ObjectKind::PackageBody,
    ObjectKind::Extension,
    ObjectKind::EventTrigger,
    ObjectKind::Publication,
    ObjectKind::Subscription,
    ObjectKind::ForeignDataWrapper,
    ObjectKind::ForeignServer,
    ObjectKind::Cast,
];

/// Sort rank of a kind; kinds not listed come last.
#[must_use]
pub fn kind_rank(kind: ObjectKind) -> usize {
    KIND_ORDER
        .iter()
        .position(|k| *k == kind)
        .unwrap_or(KIND_ORDER.len())
}

fn kind_name(kind: ObjectKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Kinds in display order: by rank, then by their wire name.
fn by_kind(a: ObjectKind, b: ObjectKind) -> Ordering {
    kind_rank(a)
        .cmp(&kind_rank(b))
        .then_with(|| kind_name(a).cmp(&kind_name(b)))
}

/// The kinds of a container worth one list call each, in display order
/// (never databases or schemas: they are the containers the overview
/// shows).
#[must_use]
pub fn overview_kinds(kinds: &[KindCount]) -> Vec<ObjectKind> {
    let mut out: Vec<ObjectKind> = kinds
        .iter()
        .filter(|k| k.count > 0 && !matches!(k.kind, ObjectKind::Database | ObjectKind::Schema))
        .map(|k| k.kind)
        .collect();
    out.sort_by(|a, b| by_kind(*a, *b));
    out
}

/// The schema a PostgreSQL overview starts on: `public`, else the first
/// user schema, else the first one.
#[must_use]
pub fn default_schema(schemas: &[ObjectSummary]) -> Option<String> {
    let user: Vec<&ObjectSummary> = schemas.iter().filter(|s| !s.system).collect();
    user.iter()
        .find(|s| s.object.name == "public")
        .or_else(|| user.first())
        .copied()
        .or_else(|| schemas.first())
        .map(|s| s.object.name.clone())
}

/// The database a MySQL or MariaDB overview starts on: the session's
/// default schema, else the first user database, else the first one.
#[must_use]
pub fn default_database(
    databases: &[ObjectSummary],
    session_database: Option<&str>,
) -> Option<String> {
    if let Some(current) = session_database
        && databases.iter().any(|d| d.object.name == current)
    {
        return Some(current.to_owned());
    }
    databases
        .iter()
        .find(|d| !d.system)
        .or_else(|| databases.first())
        .map(|d| d.object.name.clone())
}

/// One row of the overview.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewRow {
    /// Unique among the rows.
    pub key: String,
    /// What the catalog said about the object.
    pub summary: ObjectSummary,
    /// The name shown (with a routine's signature).
    pub name: String,
    /// The kind.
    pub kind: ObjectKind,
    /// The kind as shown (`Materialized view`).
    pub kind_label: &'static str,
    /// Estimated rows, when known.
    pub rows: Option<u64>,
    /// Size on disk in bytes, when known.
    pub size: Option<u64>,
    /// The size as shown (`16.0 KiB`), empty when unknown.
    pub size_text: String,
    /// The comment, when there is one.
    pub comment: Option<String>,
}

/// The rows of the listed objects.
#[must_use]
pub fn overview_rows(summaries: Vec<ObjectSummary>) -> Vec<OverviewRow> {
    summaries
        .into_iter()
        .map(|summary| OverviewRow {
            key: object_identity(&summary.object),
            name: display_name(&summary.object, false),
            kind: summary.object.kind,
            kind_label: kind_label(summary.object.kind, false),
            rows: summary.row_estimate,
            size: summary.size_bytes,
            size_text: format_bytes(summary.size_bytes),
            comment: summary.comment.clone(),
            summary,
        })
        .collect()
}

/// The tree node of a row, so the overview shares the tree's menus and
/// actions.
#[must_use]
pub fn row_node(connection_id: &str, row: &OverviewRow) -> ObjNode {
    ObjNode::Object {
        key: format!("overview:{connection_id}:{}", row.key),
        connection_id: connection_id.to_owned(),
        name: row.name.clone(),
        summary: row.summary.clone(),
    }
}

/// The column the rows are sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SortColumn {
    /// The name.
    Name,
    /// The kind (tables first).
    Kind,
    /// Estimated rows.
    Rows,
    /// Size on disk.
    Size,
    /// The comment.
    Comment,
}

/// How the rows are sorted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SortState {
    /// The column.
    pub column: SortColumn,
    /// Largest or last first.
    pub descending: bool,
}

impl Default for SortState {
    /// By kind (tables first), then by name.
    fn default() -> Self {
        Self {
            column: SortColumn::Kind,
            descending: false,
        }
    }
}

/// Names compare case-insensitively, then exactly, then by key, so the
/// order is total.
fn by_name(a: &OverviewRow, b: &OverviewRow) -> Ordering {
    a.name
        .to_lowercase()
        .cmp(&b.name.to_lowercase())
        .then_with(|| a.name.cmp(&b.name))
        .then_with(|| a.key.cmp(&b.key))
}

enum Value<'a> {
    Number(u64),
    Text(&'a str),
    Rank(usize),
}

fn compare_values(a: &Value<'_>, b: &Value<'_>) -> Ordering {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.cmp(b),
        (Value::Rank(a), Value::Rank(b)) => a.cmp(b),
        (Value::Text(a), Value::Text(b)) => a
            .to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b)),
        _ => Ordering::Equal,
    }
}

/// Sorts rows by a column, with ties broken by kind and name. Empty
/// values (unknown row counts, no comment) stay at the end in both
/// directions.
pub fn sort_rows(rows: &mut [OverviewRow], sort: SortState) {
    fn value(row: &OverviewRow, column: SortColumn) -> Option<Value<'_>> {
        match column {
            SortColumn::Name => Some(Value::Text(&row.name)),
            SortColumn::Kind => Some(Value::Rank(kind_rank(row.kind))),
            SortColumn::Rows => row.rows.map(Value::Number),
            SortColumn::Size => row.size.map(Value::Number),
            SortColumn::Comment => row
                .comment
                .as_deref()
                .filter(|c| !c.is_empty())
                .map(Value::Text),
        }
    }
    rows.sort_by(|a, b| {
        let compared = match (value(a, sort.column), value(b, sort.column)) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => return Ordering::Greater,
            (Some(_), None) => return Ordering::Less,
            (Some(va), Some(vb)) => {
                let ordering = compare_values(&va, &vb);
                if sort.descending {
                    ordering.reverse()
                } else {
                    ordering
                }
            }
        };
        compared
            .then_with(|| by_kind(a.kind, b.kind))
            .then_with(|| by_name(a, b))
    });
}

/// Which rows show.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewFilter {
    /// Matches the name or the comment, case-insensitively.
    #[serde(default)]
    pub text: String,
    /// Kinds to show; empty shows every kind.
    #[serde(default)]
    pub kinds: BTreeSet<ObjectKind>,
}

/// The kind filter that applies: the chosen kinds that still have rows.
/// A filter whose kinds all left the list (another schema, a refresh)
/// applies as no filter, so it can never hide everything without a chip
/// to undo it.
#[must_use]
pub fn effective_kinds(
    chosen: &BTreeSet<ObjectKind>,
    rows: &[OverviewRow],
) -> BTreeSet<ObjectKind> {
    chosen
        .iter()
        .copied()
        .filter(|kind| rows.iter().any(|r| r.kind == *kind))
        .collect()
}

/// Rows whose name or comment contains the text, of the chosen kinds.
#[must_use]
pub fn filter_rows(rows: &[OverviewRow], filter: &OverviewFilter) -> Vec<OverviewRow> {
    let needle = filter.text.trim().to_lowercase();
    rows.iter()
        .filter(|row| {
            (filter.kinds.is_empty() || filter.kinds.contains(&row.kind))
                && (needle.is_empty()
                    || row.name.to_lowercase().contains(&needle)
                    || row
                        .comment
                        .as_deref()
                        .is_some_and(|c| c.to_lowercase().contains(&needle)))
        })
        .cloned()
        .collect()
}

/// A filter chip: one per kind present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KindChip {
    /// The kind.
    pub kind: ObjectKind,
    /// Its plural label.
    pub label: &'static str,
    /// How many rows have it.
    pub count: usize,
}

/// One chip per kind present, in display order, with counts.
#[must_use]
pub fn kind_chips(rows: &[OverviewRow]) -> Vec<KindChip> {
    let mut counts: HashMap<ObjectKind, usize> = HashMap::new();
    for row in rows {
        *counts.entry(row.kind).or_default() += 1;
    }
    let mut chips: Vec<KindChip> = counts
        .into_iter()
        .map(|(kind, count)| KindChip {
            kind,
            label: kind_label(kind, true),
            count,
        })
        .collect();
    chips.sort_by(|a, b| by_kind(a.kind, b.kind));
    chips
}

const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB", "TiB", "PiB"];

/// A byte count in binary units with one decimal from KiB up
/// (`16.0 KiB`); empty when unknown.
#[must_use]
pub fn format_bytes(bytes: Option<u64>) -> String {
    let Some(bytes) = bytes else {
        return String::new();
    };
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    #[allow(clippy::cast_precision_loss)] // a size shown with one decimal
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// What the overview shows of its listing.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverviewView {
    /// The rows that pass the filter, in order.
    pub rows: Vec<OverviewRow>,
    /// One chip per kind in the listing.
    pub chips: Vec<KindChip>,
    /// The kinds the filter applies (see [`effective_kinds`]).
    pub kinds: BTreeSet<ObjectKind>,
    /// Rows in the listing.
    pub total: usize,
}

/// Lists every object of a container: the kinds in it, then one list per
/// kind, in display order.
///
/// # Errors
/// What the catalog returns.
pub async fn list_container(
    source: &dyn CatalogSource,
    session_id: &str,
    container: &Container,
    include_system: bool,
) -> CmdResult<Vec<OverviewRow>> {
    let kinds = overview_kinds(&source.kinds(session_id, container, include_system).await?);
    // One after another: the lists share one metadata session, which
    // serves one call at a time.
    let mut summaries = Vec::new();
    for kind in kinds {
        summaries.extend(
            source
                .list(session_id, container, kind, include_system)
                .await?,
        );
    }
    Ok(overview_rows(summaries))
}

/// One entry of the overview's picker: a schema (PostgreSQL) or a
/// database (MySQL, MariaDB).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    /// Its name.
    pub name: String,
    /// A system schema or database.
    pub system: bool,
}

/// What an overview needs before it can list.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum Prepared {
    /// Open a session on this PostgreSQL database (see
    /// [`ObjectBrowser::attach`]), then prepare again.
    #[serde(rename_all = "camelCase")]
    NeedsSession {
        /// The database.
        database: String,
    },
    /// Ready to list.
    #[serde(rename_all = "camelCase")]
    Ready {
        /// The session the lists run on.
        session_id: String,
        /// Its engine.
        engine: Engine,
        /// The PostgreSQL database the picker's schemas are in; `None` for
        /// the other engines, whose picker lists databases.
        database: Option<String>,
        /// `Schema` or `Database`.
        picker_label: &'static str,
        /// What the picker offers (system entries only when shown).
        choices: Vec<Choice>,
        /// The entry the overview starts on.
        choice: Option<String>,
        /// The engine's capabilities, when they could be read.
        capabilities: Option<Capabilities>,
        /// Why they could not: edit actions stay out of the menus until a
        /// refresh.
        capabilities_error: Option<String>,
    },
}

/// Reads what an overview of a connection needs: the session to list on
/// (`session_id` is the connection's own; another PostgreSQL database
/// uses the browser's session on it), the picker's entries with the one to
/// start on, and the capabilities. `database`: the PostgreSQL database to
/// show, `None` for the session's own.
///
/// # Errors
/// What the catalog returns, or `invalid` when a PostgreSQL session does
/// not say its database.
pub async fn prepare_overview(
    source: &dyn CatalogSource,
    browser: &ObjectBrowser,
    connection_id: &str,
    session_id: &str,
    database: Option<&str>,
) -> CmdResult<Prepared> {
    let info = source.session_info(session_id)?;
    let pg = info.engine == Engine::Postgres;
    let (session, database) = if pg {
        let Some(database) = database
            .map(str::to_owned)
            .or_else(|| info.database.clone())
        else {
            return Err(CmdError::Invalid {
                message: "This session did not report its database, so its schemas cannot be \
                          listed. Reconnect."
                    .into(),
            });
        };
        if info.database.as_deref() == Some(database.as_str()) {
            (session_id.to_owned(), Some(database))
        } else {
            match browser.session_of(source, connection_id, Some(&database)) {
                Some(session) => (session, Some(database)),
                None => return Ok(Prepared::NeedsSession { database }),
            }
        }
    } else {
        (session_id.to_owned(), None)
    };
    let capabilities = source.capabilities(&session).await;
    let list = match &database {
        Some(database) => source.schemas(&session, database).await?,
        None => source.databases(&session).await?,
    };
    let include = browser.include_system(source, connection_id);
    let visible: Vec<ObjectSummary> = list
        .iter()
        .filter(|c| include || !c.system)
        .cloned()
        .collect();
    // The default comes from what the picker shows; with nothing visible,
    // from everything, shown too.
    let pool = if visible.is_empty() { list } else { visible };
    let choice = if pg {
        default_schema(&pool)
    } else {
        default_database(&pool, info.database.as_deref())
    };
    let (capabilities, capabilities_error) = match capabilities {
        Ok(capabilities) => (Some(capabilities), None),
        Err(error) => (None, Some(crate::present::present_error(&error).message)),
    };
    Ok(Prepared::Ready {
        session_id: session,
        engine: info.engine,
        database,
        picker_label: if pg { "Schema" } else { "Database" },
        choices: pool
            .into_iter()
            .map(|c| Choice {
                name: c.object.name,
                system: c.system,
            })
            .collect(),
        choice,
        capabilities,
        capabilities_error,
    })
}

/// The container an overview lists: a schema of a PostgreSQL database, or
/// a database of the other engines.
#[must_use]
pub fn overview_container(database: Option<&str>, choice: &str) -> Container {
    match database {
        Some(database) => Container {
            database: Some(database.to_owned()),
            schema: Some(choice.to_owned()),
            parent: None,
        },
        None => Container {
            database: Some(choice.to_owned()),
            schema: None,
            parent: None,
        },
    }
}

/// The listings of the open overviews.
#[derive(Debug, Default)]
pub struct Overviews {
    next: AtomicU64,
    listings: Mutex<HashMap<u64, Vec<OverviewRow>>>,
}

impl Overviews {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Vec<OverviewRow>>> {
        self.listings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Lists a container and keeps the rows under a new id, replacing the
    /// listing `replace` (an overview that loads again).
    ///
    /// # Errors
    /// What the catalog returns.
    pub async fn list(
        &self,
        source: &dyn CatalogSource,
        session_id: &str,
        container: &Container,
        include_system: bool,
        replace: Option<u64>,
    ) -> CmdResult<u64> {
        let rows = list_container(source, session_id, container, include_system).await?;
        let id = self.next.fetch_add(1, AtomicOrdering::Relaxed) + 1;
        let mut listings = self.lock();
        if let Some(old) = replace {
            listings.remove(&old);
        }
        listings.insert(id, rows);
        Ok(id)
    }

    /// The rows of a listing in an order and through a filter.
    ///
    /// # Errors
    /// `notFound` for a listing that is no longer kept.
    pub fn view(
        &self,
        id: u64,
        sort: SortState,
        filter: &OverviewFilter,
    ) -> CmdResult<OverviewView> {
        let listings = self.lock();
        let all = listings.get(&id).ok_or_else(|| CmdError::NotFound {
            message: "That overview is no longer kept. Refresh it.".into(),
        })?;
        let kinds = effective_kinds(&filter.kinds, all);
        let applied = OverviewFilter {
            text: filter.text.clone(),
            kinds: kinds.clone(),
        };
        let mut rows = filter_rows(all, &applied);
        sort_rows(&mut rows, sort);
        Ok(OverviewView {
            rows,
            chips: kind_chips(all),
            kinds,
            total: all.len(),
        })
    }

    /// Forgets a listing (its overview closed).
    pub fn forget(&self, id: u64) {
        self.lock().remove(&id);
    }
}
