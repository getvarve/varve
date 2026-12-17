//! The nodes of the object tree under a connection and how they are built
//! from what the catalog answers.
//!
//! Moved out of the Vue UI (`packages/ui/src/lib/tree.ts`, the object
//! browser part, and the helpers of `packages/ui/src/api/catalog.ts`).

use serde::{Deserialize, Serialize};
use varve_catalog::{Capabilities, Container, KindCount, ObjectKind, ObjectRef, ObjectSummary};
use varve_core::Engine;

/// Live server panels a node opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LivePanel {
    /// Processes (sessions on the server).
    Processes,
    /// Server variables.
    Variables,
    /// Server status counters.
    ServerStatus,
    /// Galera cluster state.
    Galera,
    /// Redis `INFO`.
    RedisInfo,
    /// Redis clients.
    RedisClients,
    /// Redis slow log.
    RedisSlowlog,
    /// Redis latency.
    RedisLatency,
    /// Redis configuration.
    RedisConfig,
    /// Redis memory.
    RedisMemory,
    /// Redis functions (Redis 7 and later).
    RedisFunctions,
    /// Redis Cluster and Sentinel.
    RedisTopology,
    /// Redis modules and Search.
    RedisModules,
}

impl LivePanel {
    /// The panel's name in the tree.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Processes => "Processes",
            Self::Variables => "Server variables",
            Self::ServerStatus => "Server status",
            Self::Galera => "Galera cluster",
            Self::RedisInfo => "Server info",
            Self::RedisClients => "Clients",
            Self::RedisSlowlog => "Slow log",
            Self::RedisLatency => "Latency",
            Self::RedisConfig => "Config",
            Self::RedisMemory => "Memory",
            Self::RedisFunctions => "Functions",
            Self::RedisTopology => "Cluster and Sentinel",
            Self::RedisModules => "Modules and Search",
        }
    }
}

/// Tree entries that open a tool of the connection rather than an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BrowserAction {
    /// The Redis key browser.
    Keys,
    /// The Redis console.
    Console,
    /// PostgreSQL `LISTEN`/`NOTIFY`.
    Notify,
    /// Redis Pub/Sub.
    Pubsub,
}

/// One node of the object tree under a connection. `key` is unique across
/// the whole sidebar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ObjNode {
    /// A database (PostgreSQL) or schema (MySQL, MariaDB).
    #[serde(rename_all = "camelCase")]
    Database {
        /// Unique key.
        key: String,
        /// The connection the node belongs to.
        connection_id: String,
        /// The name shown.
        name: String,
        /// What the catalog said about it.
        summary: ObjectSummary,
        /// The database the connection's session is on (PostgreSQL).
        current: bool,
    },
    /// A PostgreSQL schema.
    #[serde(rename_all = "camelCase")]
    Schema {
        /// Unique key.
        key: String,
        /// The connection the node belongs to.
        connection_id: String,
        /// The database it is in.
        database: String,
        /// The name shown.
        name: String,
        /// What the catalog said about it.
        summary: ObjectSummary,
    },
    /// The objects of one kind in a container.
    #[serde(rename_all = "camelCase")]
    Group {
        /// Unique key.
        key: String,
        /// The connection the node belongs to.
        connection_id: String,
        /// Where its objects are.
        container: Container,
        /// Their kind.
        kind: ObjectKind,
        /// How many there are.
        count: u64,
        /// The name shown (the kind in plural).
        name: String,
    },
    /// One object.
    #[serde(rename_all = "camelCase")]
    Object {
        /// Unique key.
        key: String,
        /// The connection the node belongs to.
        connection_id: String,
        /// The name shown.
        name: String,
        /// What the catalog said about it.
        summary: ObjectSummary,
    },
    /// A fixed group (the server tools); its children never load.
    #[serde(rename_all = "camelCase")]
    Section {
        /// Unique key.
        key: String,
        /// The connection the node belongs to.
        connection_id: String,
        /// The name shown.
        name: String,
        /// The tools in it.
        children: Vec<ObjNode>,
    },
    /// A live server panel.
    #[serde(rename_all = "camelCase")]
    Panel {
        /// Unique key.
        key: String,
        /// The connection the node belongs to.
        connection_id: String,
        /// The name shown.
        name: String,
        /// The panel it opens.
        panel: LivePanel,
    },
    /// A Redis database with keys.
    #[serde(rename_all = "camelCase")]
    RedisDb {
        /// Unique key.
        key: String,
        /// The connection the node belongs to.
        connection_id: String,
        /// The name shown (`db0`).
        name: String,
        /// The database index.
        db: u16,
        /// The number of keys, as text (it can pass 2^53).
        keys: String,
    },
    /// A tool of the connection.
    #[serde(rename_all = "camelCase")]
    Action {
        /// Unique key.
        key: String,
        /// The connection the node belongs to.
        connection_id: String,
        /// The name shown.
        name: String,
        /// The tool it opens.
        action: BrowserAction,
    },
}

impl ObjNode {
    /// The node's unique key.
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::Database { key, .. }
            | Self::Schema { key, .. }
            | Self::Group { key, .. }
            | Self::Object { key, .. }
            | Self::Section { key, .. }
            | Self::Panel { key, .. }
            | Self::RedisDb { key, .. }
            | Self::Action { key, .. } => key,
        }
    }

    /// The name shown for the node.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Database { name, .. }
            | Self::Schema { name, .. }
            | Self::Group { name, .. }
            | Self::Object { name, .. }
            | Self::Section { name, .. }
            | Self::Panel { name, .. }
            | Self::RedisDb { name, .. }
            | Self::Action { name, .. } => name,
        }
    }

    /// The connection the node belongs to.
    #[must_use]
    pub fn connection_id(&self) -> &str {
        match self {
            Self::Database { connection_id, .. }
            | Self::Schema { connection_id, .. }
            | Self::Group { connection_id, .. }
            | Self::Object { connection_id, .. }
            | Self::Section { connection_id, .. }
            | Self::Panel { connection_id, .. }
            | Self::RedisDb { connection_id, .. }
            | Self::Action { connection_id, .. } => connection_id,
        }
    }

    /// True for nodes that have (or may have) children.
    #[must_use]
    pub fn expandable(&self) -> bool {
        match self {
            Self::Database { .. }
            | Self::Schema { .. }
            | Self::Group { .. }
            | Self::Section { .. } => true,
            Self::Object { summary, .. } => summary.has_children,
            Self::Panel { .. } | Self::RedisDb { .. } | Self::Action { .. } => false,
        }
    }

    /// The database the node's catalog calls must run in. PostgreSQL
    /// browses each database through its own session; MySQL and MariaDB
    /// use one session for all.
    #[must_use]
    pub fn database(&self) -> Option<&str> {
        match self {
            Self::Database { name, .. } => Some(name),
            Self::Schema { database, .. } => Some(database),
            Self::Group { container, .. } => container.database.as_deref(),
            Self::Object { summary, .. } => summary.object.database.as_deref(),
            Self::Section { .. }
            | Self::Panel { .. }
            | Self::RedisDb { .. }
            | Self::Action { .. } => None,
        }
    }

    /// The catalog object the node stands for (a database, a schema or an
    /// object), if any.
    #[must_use]
    pub fn object(&self) -> Option<&ObjectRef> {
        match self {
            Self::Database { summary, .. }
            | Self::Schema { summary, .. }
            | Self::Object { summary, .. } => Some(&summary.object),
            _ => None,
        }
    }
}

/// The key the object tree of a connection hangs from.
#[must_use]
pub fn object_root_key(connection_id: &str) -> String {
    format!("objects:{connection_id}")
}

/// A child key: the parent's key plus an escaped part, so different names
/// never collide (the part is escaped as JavaScript's `encodeURIComponent`
/// does, so `/` never appears in it).
#[must_use]
pub fn child_key(parent: &str, part: &str) -> String {
    let mut key = String::with_capacity(parent.len() + part.len() + 1);
    key.push_str(parent);
    key.push('/');
    for byte in part.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            key.push(char::from(byte));
        } else {
            key.push_str(&format!("%{byte:02X}"));
        }
    }
    key
}

/// "Table" for one object of a kind, "Tables" for its group in the tree.
#[must_use]
pub fn kind_label(kind: ObjectKind, plural: bool) -> &'static str {
    let (one, many) = match kind {
        ObjectKind::Database => ("Database", "Databases"),
        ObjectKind::Schema => ("Schema", "Schemas"),
        ObjectKind::Table => ("Table", "Tables"),
        ObjectKind::PartitionedTable => ("Partitioned table", "Partitioned tables"),
        ObjectKind::Partition => ("Partition", "Partitions"),
        ObjectKind::View => ("View", "Views"),
        ObjectKind::MaterializedView => ("Materialized view", "Materialized views"),
        ObjectKind::Column => ("Column", "Columns"),
        ObjectKind::Index => ("Index", "Indexes"),
        ObjectKind::Constraint => ("Constraint", "Constraints"),
        ObjectKind::Sequence => ("Sequence", "Sequences"),
        ObjectKind::Function => ("Function", "Functions"),
        ObjectKind::Procedure => ("Procedure", "Procedures"),
        ObjectKind::Aggregate => ("Aggregate", "Aggregates"),
        ObjectKind::Trigger => ("Trigger", "Triggers"),
        ObjectKind::EventTrigger => ("Event trigger", "Event triggers"),
        ObjectKind::EnumType => ("Enum type", "Enum types"),
        ObjectKind::CompositeType => ("Composite type", "Composite types"),
        ObjectKind::Domain => ("Domain", "Domains"),
        ObjectKind::RangeType => ("Range type", "Range types"),
        ObjectKind::Extension => ("Extension", "Extensions"),
        ObjectKind::Rule => ("Rule", "Rules"),
        ObjectKind::Policy => ("Policy", "Policies"),
        ObjectKind::Publication => ("Publication", "Publications"),
        ObjectKind::Subscription => ("Subscription", "Subscriptions"),
        ObjectKind::ForeignDataWrapper => ("Foreign data wrapper", "Foreign data wrappers"),
        ObjectKind::ForeignServer => ("Foreign server", "Foreign servers"),
        ObjectKind::ForeignTable => ("Foreign table", "Foreign tables"),
        ObjectKind::Tablespace => ("Tablespace", "Tablespaces"),
        ObjectKind::Collation => ("Collation", "Collations"),
        ObjectKind::Cast => ("Cast", "Casts"),
        ObjectKind::Operator => ("Operator", "Operators"),
        ObjectKind::Event => ("Event", "Events"),
        ObjectKind::Package => ("Package", "Packages"),
        ObjectKind::PackageBody => ("Package body", "Package bodies"),
    };
    if plural { many } else { one }
}

/// Kinds whose rows can be read as a table (data view, "select rows").
pub const DATA_KINDS: &[ObjectKind] = &[
    ObjectKind::Table,
    ObjectKind::PartitionedTable,
    ObjectKind::Partition,
    ObjectKind::View,
    ObjectKind::MaterializedView,
    ObjectKind::ForeignTable,
];

/// A stable text identity of an object, for tree keys: the JSON array
/// `[kind, database, schema, parent, name, signature]`.
#[must_use]
pub fn object_identity(object: &ObjectRef) -> String {
    serde_json::to_string(&(
        object.kind,
        &object.database,
        &object.schema,
        &object.parent,
        &object.name,
        &object.signature,
    ))
    .unwrap_or_else(|_| object.name.clone())
}

/// The object's name as shown to people: with the overload signature of a
/// routine and, when `with_parent`, the table of a child object.
#[must_use]
pub fn display_name(object: &ObjectRef, with_parent: bool) -> String {
    let routine = matches!(
        object.kind,
        ObjectKind::Function | ObjectKind::Procedure | ObjectKind::Aggregate
    );
    let name = match (&object.signature, routine) {
        (Some(signature), true) => format!("{}({signature})", object.name),
        _ => object.name.clone(),
    };
    match (&object.parent, with_parent) {
        (Some(parent), true) => format!("{parent}.{name}"),
        _ => name,
    }
}

/// Quotes an identifier for the engine: PostgreSQL `"name"`, MySQL and
/// MariaDB `` `name` ``.
#[must_use]
pub fn quote_ident(engine: Engine, name: &str) -> String {
    if engine == Engine::Postgres {
        format!("\"{}\"", name.replace('"', "\"\""))
    } else {
        format!("`{}`", name.replace('`', "``"))
    }
}

/// The schema (PostgreSQL) or database (MySQL, MariaDB) qualified, quoted
/// name of an object.
#[must_use]
pub fn qualified_name(engine: Engine, object: &ObjectRef) -> String {
    let scope = if engine == Engine::Postgres {
        &object.schema
    } else {
        &object.database
    };
    match scope {
        Some(scope) => format!(
            "{}.{}",
            quote_ident(engine, scope),
            quote_ident(engine, &object.name)
        ),
        None => quote_ident(engine, &object.name),
    }
}

/// A query that reads the first rows of a table or view.
#[must_use]
pub fn select_rows_sql(engine: Engine, object: &ObjectRef, limit: u32) -> String {
    format!(
        "SELECT * FROM {} LIMIT {limit};",
        qualified_name(engine, object)
    )
}

fn group_nodes(
    parent_key: &str,
    connection_id: &str,
    container: &Container,
    kinds: &[KindCount],
    skip: &[ObjectKind],
) -> Vec<ObjNode> {
    kinds
        .iter()
        .filter(|k| k.count > 0 && !skip.contains(&k.kind))
        .map(|k| ObjNode::Group {
            key: child_key(parent_key, &format!("g:{}", kind_name(k.kind))),
            connection_id: connection_id.to_owned(),
            container: container.clone(),
            kind: k.kind,
            count: k.count,
            name: kind_label(k.kind, true).to_owned(),
        })
        .collect()
}

/// The kind's name on the wire (`partitionedTable`).
fn kind_name(kind: ObjectKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// What the root of a PostgreSQL, MySQL or MariaDB tree is built from.
#[derive(Debug, Clone)]
pub struct SqlRoot<'a> {
    /// The connection.
    pub connection_id: &'a str,
    /// Its engine (never Redis).
    pub engine: Engine,
    /// What the server can do.
    pub capabilities: &'a Capabilities,
    /// The databases.
    pub databases: &'a [ObjectSummary],
    /// Kinds of the server container (tablespaces, ...).
    pub server_kinds: &'a [KindCount],
    /// The database the browse session is on (PostgreSQL), marked current.
    pub current_database: Option<&'a str>,
    /// Show system objects.
    pub include_system: bool,
}

/// Databases, server-wide groups and the server tools of a PostgreSQL,
/// MySQL or MariaDB connection.
#[must_use]
pub fn sql_root_nodes(input: &SqlRoot<'_>) -> Vec<ObjNode> {
    let root = object_root_key(input.connection_id);
    let id = input.connection_id;
    let mut nodes: Vec<ObjNode> = input
        .databases
        .iter()
        .filter(|d| input.include_system || !d.system)
        .map(|d| ObjNode::Database {
            key: child_key(&root, &format!("db:{}", d.object.name)),
            connection_id: id.to_owned(),
            name: d.object.name.clone(),
            summary: d.clone(),
            current: input.current_database == Some(d.object.name.as_str()),
        })
        .collect();
    nodes.extend(group_nodes(
        &root,
        id,
        &Container::default(),
        input.server_kinds,
        &[ObjectKind::Database],
    ));
    let section_key = child_key(&root, "server");
    let mut panels = vec![
        LivePanel::Processes,
        LivePanel::Variables,
        LivePanel::ServerStatus,
    ];
    if input.capabilities.features.iter().any(|f| f == "galera") {
        panels.push(LivePanel::Galera);
    }
    let mut tools = panel_nodes(&section_key, id, &panels);
    if input.engine == Engine::Postgres {
        tools.push(ObjNode::Action {
            key: child_key(&section_key, "notify"),
            connection_id: id.to_owned(),
            name: "Notifications".to_owned(),
            action: BrowserAction::Notify,
        });
    }
    nodes.push(ObjNode::Section {
        key: section_key,
        connection_id: id.to_owned(),
        name: "Server".to_owned(),
        children: tools,
    });
    nodes
}

fn panel_nodes(section_key: &str, connection_id: &str, panels: &[LivePanel]) -> Vec<ObjNode> {
    panels
        .iter()
        .map(|&panel| ObjNode::Panel {
            key: child_key(section_key, &panel_name(panel)),
            connection_id: connection_id.to_owned(),
            name: panel.label().to_owned(),
            panel,
        })
        .collect()
}

fn panel_name(panel: LivePanel) -> String {
    serde_json::to_value(panel)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Children of a database: for PostgreSQL its schemas, then the
/// database-wide groups (extensions, event triggers, ...); for MySQL and
/// MariaDB the object groups.
#[must_use]
pub fn database_children(
    key: &str,
    connection_id: &str,
    database: &str,
    engine: Engine,
    kinds: &[KindCount],
    schemas: &[ObjectSummary],
    include_system: bool,
) -> Vec<ObjNode> {
    let container = Container {
        database: Some(database.to_owned()),
        schema: None,
        parent: None,
    };
    if engine != Engine::Postgres {
        return group_nodes(key, connection_id, &container, kinds, &[]);
    }
    let mut nodes: Vec<ObjNode> = schemas
        .iter()
        .filter(|s| include_system || !s.system)
        .map(|s| ObjNode::Schema {
            key: child_key(key, &format!("s:{}", s.object.name)),
            connection_id: connection_id.to_owned(),
            database: database.to_owned(),
            name: s.object.name.clone(),
            summary: s.clone(),
        })
        .collect();
    nodes.extend(group_nodes(
        key,
        connection_id,
        &container,
        kinds,
        &[ObjectKind::Schema],
    ));
    nodes
}

/// The object groups of a PostgreSQL schema.
#[must_use]
pub fn schema_children(
    key: &str,
    connection_id: &str,
    database: &str,
    schema: &str,
    kinds: &[KindCount],
) -> Vec<ObjNode> {
    let container = Container {
        database: Some(database.to_owned()),
        schema: Some(schema.to_owned()),
        parent: None,
    };
    group_nodes(key, connection_id, &container, kinds, &[])
}

/// The objects of a group.
#[must_use]
pub fn group_children(key: &str, connection_id: &str, objects: &[ObjectSummary]) -> Vec<ObjNode> {
    objects
        .iter()
        .map(|summary| ObjNode::Object {
            key: child_key(key, &object_identity(&summary.object)),
            connection_id: connection_id.to_owned(),
            name: display_name(&summary.object, false),
            summary: summary.clone(),
        })
        .collect()
}

/// The child groups of an object (a table's indexes, triggers, partitions,
/// ...).
#[must_use]
pub fn object_children(
    key: &str,
    connection_id: &str,
    object: &ObjectRef,
    kinds: &[KindCount],
) -> Vec<ObjNode> {
    let container = Container {
        database: object.database.clone(),
        schema: object.schema.clone(),
        parent: Some(object.clone()),
    };
    group_nodes(key, connection_id, &container, kinds, &[])
}

/// A Redis database and its key count, for [`redis_root_nodes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedisDbCount {
    /// The database index.
    pub db: u16,
    /// The number of keys.
    pub keys: u64,
}

/// Tools, databases and server panels of a Redis connection. "Modules and
/// Search" shows only when `modules` says the server has a module or
/// Search (`true` when that could not be read).
#[must_use]
pub fn redis_root_nodes(
    connection_id: &str,
    keyspace: &[RedisDbCount],
    server_major: u32,
    modules: bool,
) -> Vec<ObjNode> {
    let root = object_root_key(connection_id);
    let section_key = child_key(&root, "server");
    let mut panels = vec![
        LivePanel::RedisInfo,
        LivePanel::RedisClients,
        LivePanel::RedisSlowlog,
        LivePanel::RedisLatency,
        LivePanel::RedisConfig,
        LivePanel::RedisMemory,
    ];
    if server_major >= 7 {
        panels.push(LivePanel::RedisFunctions);
    }
    panels.push(LivePanel::RedisTopology);
    if modules {
        panels.push(LivePanel::RedisModules);
    }
    let mut tools = panel_nodes(&section_key, connection_id, &panels);
    tools.push(ObjNode::Action {
        key: child_key(&section_key, "pubsub"),
        connection_id: connection_id.to_owned(),
        name: "Pub/Sub".to_owned(),
        action: BrowserAction::Pubsub,
    });
    let mut dbs = keyspace.to_vec();
    dbs.sort_by_key(|d| d.db);
    let mut nodes = vec![
        ObjNode::Action {
            key: child_key(&root, "keys"),
            connection_id: connection_id.to_owned(),
            name: "Browse keys".to_owned(),
            action: BrowserAction::Keys,
        },
        ObjNode::Action {
            key: child_key(&root, "console"),
            connection_id: connection_id.to_owned(),
            name: "Console".to_owned(),
            action: BrowserAction::Console,
        },
    ];
    nodes.extend(dbs.into_iter().map(|d| ObjNode::RedisDb {
        key: child_key(&root, &format!("db:{}", d.db)),
        connection_id: connection_id.to_owned(),
        name: format!("db{}", d.db),
        db: d.db,
        keys: d.keys.to_string(),
    }));
    nodes.push(ObjNode::Section {
        key: section_key,
        connection_id: connection_id.to_owned(),
        name: "Server".to_owned(),
        children: tools,
    });
    nodes
}

/// Whether a Redis module report means the server has a module or Search:
/// a feature that is available, a loaded module other than Valkey's
/// built-in `lua`, or a report that cannot tell (neither `COMMAND INFO`
/// nor `MODULE LIST` may run), so the panel stays and says what it cannot
/// tell.
#[must_use]
pub fn has_modules(report: &varve_driver_redis::ModuleReport) -> bool {
    let cannot_tell = report.modules.is_none()
        && !report.features.is_empty()
        && report.features.iter().all(|f| {
            !f.available
                && f.reason
                    .as_deref()
                    .is_some_and(|r| r.starts_with("Varve cannot tell"))
        });
    cannot_tell
        || report.features.iter().any(|f| f.available)
        || report
            .modules
            .iter()
            .flatten()
            .any(|m| !m.name.eq_ignore_ascii_case("lua"))
}
