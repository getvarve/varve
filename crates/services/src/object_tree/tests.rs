//! The cases of the Vue UI's `lib/tree.test.ts` (object tree part),
//! `components/tree/objectBrowser.test.ts`, `objectActions.test.ts`,
//! `collapse.test.ts` and `components/overview/overview.test.ts`, against
//! the Rust port.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tokio::sync::Notify;
use varve_catalog::{Capabilities, Container, KindCount, ObjectKind, ObjectRef, ObjectSummary};
use varve_core::Engine;
use varve_driver::ServerInfo;
use varve_driver_redis::{FeatureSupport, LoadedModule, ModuleFeature, ModuleReport};
use varve_records::{
    ConnectionOptions, ConnectionProfile, Environment, Folder, SavedQuery, SshSettings, TlsSettings,
};

use super::browser::{CatalogSource, ChildState, ObjectBrowser, Step};
use super::menu::{ObjectAction, copy_text, default_action, double_click_expands, object_menu};
use super::nodes::{
    ObjNode, RedisDbCount, SqlRoot, child_key, database_children, group_children, has_modules,
    object_children, object_root_key, qualified_name, quote_ident, redis_root_nodes,
    schema_children, select_rows_sql, sql_root_nodes,
};
use super::overview::{
    OverviewFilter, Overviews, Prepared, SortColumn, SortState, default_database, default_schema,
    effective_kinds, filter_rows, format_bytes, kind_chips, overview_container, overview_kinds,
    overview_rows, prepare_overview, row_node, sort_rows,
};
use super::sidebar::{CollapsePlan, Item, SidebarItem, SidebarState, collapse_plan, sidebar_items};
use crate::commands::CmdError;
use crate::sessions::{Encryption, SessionInfo, SessionPurpose};
use crate::workspace_tree::build_tree;

type CmdResult<T> = Result<T, CmdError>;

fn object(kind: ObjectKind, name: &str, database: Option<&str>, schema: Option<&str>) -> ObjectRef {
    ObjectRef {
        kind,
        database: database.map(str::to_owned),
        schema: schema.map(str::to_owned),
        parent: None,
        name: name.to_owned(),
        signature: None,
    }
}

fn summary_of(object: ObjectRef) -> ObjectSummary {
    ObjectSummary {
        note: None,
        object,
        comment: None,
        detail: None,
        flags: Vec::new(),
        has_children: false,
        system: false,
        row_estimate: None,
        size_bytes: None,
    }
}

fn summary(kind: ObjectKind, name: &str) -> ObjectSummary {
    summary_of(object(kind, name, None, None))
}

fn system(mut summary: ObjectSummary) -> ObjectSummary {
    summary.system = true;
    summary
}

fn kinds(list: &[(ObjectKind, u64)]) -> Vec<KindCount> {
    list.iter()
        .map(|&(kind, count)| KindCount { kind, count })
        .collect()
}

fn caps(engine: Engine, features: &[&str]) -> Capabilities {
    Capabilities {
        engine,
        kinds: vec![ObjectKind::Database, ObjectKind::Schema, ObjectKind::Table],
        editable: vec![ObjectKind::Table],
        features: features.iter().map(|f| (*f).to_owned()).collect(),
    }
}

fn labels(nodes: &[ObjNode]) -> Vec<String> {
    nodes
        .iter()
        .map(|n| {
            let kind = match n {
                ObjNode::Database { .. } => "database",
                ObjNode::Schema { .. } => "schema",
                ObjNode::Group { .. } => "group",
                ObjNode::Object { .. } => "object",
                ObjNode::Section { .. } => "section",
                ObjNode::Panel { .. } => "panel",
                ObjNode::RedisDb { .. } => "redisDb",
                ObjNode::Action { .. } => "action",
            };
            format!("{kind}:{}", n.name())
        })
        .collect()
}

fn names(nodes: &[ObjNode]) -> Vec<&str> {
    nodes.iter().map(ObjNode::name).collect()
}

fn section_children(node: Option<&ObjNode>) -> Vec<&str> {
    match node {
        Some(ObjNode::Section { children, .. }) => names(children),
        _ => Vec::new(),
    }
}

// Object tree nodes.

#[test]
fn lists_databases_server_groups_and_tools_for_postgres_hiding_system_databases() {
    let capabilities = caps(Engine::Postgres, &["galera"]);
    let databases = [
        summary(ObjectKind::Database, "shop"),
        summary(ObjectKind::Database, "postgres"),
        system(summary(ObjectKind::Database, "template1")),
    ];
    let server = kinds(&[(ObjectKind::Database, 3), (ObjectKind::Tablespace, 2)]);
    let nodes = sql_root_nodes(&SqlRoot {
        connection_id: "c1",
        engine: Engine::Postgres,
        capabilities: &capabilities,
        databases: &databases,
        server_kinds: &server,
        current_database: Some("shop"),
        include_system: false,
    });
    assert_eq!(
        labels(&nodes),
        [
            "database:shop",
            "database:postgres",
            "group:Tablespaces",
            "section:Server"
        ]
    );
    assert!(matches!(&nodes[0], ObjNode::Database { current: true, .. }));
    assert!(matches!(
        &nodes[1],
        ObjNode::Database { current: false, .. }
    ));
    assert_eq!(
        section_children(nodes.last()),
        [
            "Processes",
            "Server variables",
            "Server status",
            "Galera cluster",
            "Notifications"
        ]
    );
    let ObjNode::Group { container, .. } = &nodes[2] else {
        panic!("expected a group")
    };
    assert_eq!(*container, Container::default());
}

#[test]
fn mysql_has_no_notifications_and_no_galera_without_the_feature() {
    let capabilities = caps(Engine::Mysql, &[]);
    let nodes = sql_root_nodes(&SqlRoot {
        connection_id: "m1",
        engine: Engine::Mysql,
        capabilities: &capabilities,
        databases: &[summary(ObjectKind::Database, "shop")],
        server_kinds: &[],
        current_database: None,
        include_system: false,
    });
    assert_eq!(
        section_children(nodes.last()),
        ["Processes", "Server variables", "Server status"]
    );
}

#[test]
fn puts_postgres_schemas_before_database_groups_and_only_groups_for_mysql() {
    let key = child_key(&object_root_key("c1"), "db:shop");
    let counts = kinds(&[
        (ObjectKind::Schema, 2),
        (ObjectKind::Extension, 1),
        (ObjectKind::EventTrigger, 0),
    ]);
    let schemas = [
        summary_of(object(ObjectKind::Schema, "public", Some("shop"), None)),
        system(summary_of(object(
            ObjectKind::Schema,
            "pg_catalog",
            Some("shop"),
            None,
        ))),
    ];
    let hidden = database_children(
        &key,
        "c1",
        "shop",
        Engine::Postgres,
        &counts,
        &schemas,
        false,
    );
    assert_eq!(labels(&hidden), ["schema:public", "group:Extensions"]);
    let shown = database_children(
        &key,
        "c1",
        "shop",
        Engine::Postgres,
        &counts,
        &schemas,
        true,
    );
    assert_eq!(names(&shown), ["public", "pg_catalog", "Extensions"]);
    let mysql = database_children(
        &key,
        "c1",
        "shop",
        Engine::Mysql,
        &kinds(&[(ObjectKind::Table, 4), (ObjectKind::Event, 1)]),
        &[],
        false,
    );
    let groups: Vec<String> = mysql
        .iter()
        .map(|n| match n {
            ObjNode::Group { name, count, .. } => format!("{name}({count})"),
            other => other.name().to_owned(),
        })
        .collect();
    assert_eq!(groups, ["Tables(4)", "Events(1)"]);
    let ObjNode::Group { container, .. } = &mysql[0] else {
        panic!("expected a group")
    };
    assert_eq!(container.database.as_deref(), Some("shop"));
    assert_eq!(container.schema, None);
}

#[test]
fn lists_the_objects_of_a_group_and_the_child_groups_of_an_object_with_unique_keys() {
    let schema_key = child_key(&object_root_key("c1"), "s:public");
    let groups = schema_children(
        &schema_key,
        "c1",
        "shop",
        "public",
        &kinds(&[(ObjectKind::Table, 2)]),
    );
    let ObjNode::Group { key, container, .. } = &groups[0] else {
        panic!("expected a group")
    };
    assert_eq!(container.schema.as_deref(), Some("public"));
    let mut orders = summary_of(object(
        ObjectKind::Table,
        "orders",
        Some("shop"),
        Some("public"),
    ));
    orders.has_children = true;
    let objects = group_children(
        key,
        "c1",
        &[
            orders,
            summary_of(object(
                ObjectKind::Table,
                "orders/x",
                Some("shop"),
                Some("public"),
            )),
        ],
    );
    let keys: HashSet<&str> = objects.iter().map(ObjNode::key).collect();
    assert_eq!(keys.len(), 2);
    assert!(
        objects
            .iter()
            .all(|o| !o.key()[key.len() + 1..].contains('/'))
    );
    let ObjNode::Object { key, summary, .. } = &objects[0] else {
        panic!("expected an object")
    };
    let children = object_children(
        key,
        "c1",
        &summary.object,
        &kinds(&[(ObjectKind::Index, 3)]),
    );
    let ObjNode::Group { container, .. } = &children[0] else {
        panic!("expected a group")
    };
    assert_eq!(container.parent.as_ref(), Some(&summary.object));
}

#[test]
fn shows_overloaded_routines_with_their_signature() {
    let routine = |signature: &str| {
        let mut f = object(ObjectKind::Function, "f", Some("d"), Some("s"));
        f.signature = Some(signature.to_owned());
        summary_of(f)
    };
    let nodes = group_children("g", "c1", &[routine("integer"), routine("text")]);
    assert_eq!(names(&nodes), ["f(integer)", "f(text)"]);
    assert_ne!(nodes[0].key(), nodes[1].key());
}

#[test]
fn builds_the_redis_tree_with_databases_in_order_and_functions_only_from_redis_7() {
    let keyspace = [
        RedisDbCount { db: 3, keys: 10 },
        RedisDbCount { db: 0, keys: 1200 },
    ];
    let nodes = redis_root_nodes("r1", &keyspace, 6, false);
    assert_eq!(
        names(&nodes),
        ["Browse keys", "Console", "db0", "db3", "Server"]
    );
    let six = section_children(nodes.last());
    assert!(!six.contains(&"Functions"));
    assert!(six.contains(&"Pub/Sub"));
    let seven = redis_root_nodes("r1", &[], 7, false);
    assert!(section_children(seven.last()).contains(&"Functions"));
    assert!(matches!(&nodes[2], ObjNode::RedisDb { keys, .. } if keys == "1200"));
}

fn feature(available: bool, reason: Option<&str>) -> FeatureSupport {
    FeatureSupport {
        feature: ModuleFeature::Search,
        available,
        reason: reason.map(str::to_owned),
    }
}

fn report(features: Vec<FeatureSupport>, modules: Option<Vec<&str>>) -> ModuleReport {
    ModuleReport {
        features,
        modules: modules.map(|names| {
            names
                .into_iter()
                .map(|name| LoadedModule {
                    name: name.to_owned(),
                    version: Some("1".to_owned()),
                })
                .collect()
        }),
        key_types: Vec::new(),
    }
}

#[test]
fn shows_modules_and_search_only_when_the_server_has_a_module_or_search() {
    let panels = |modules| {
        section_children(
            redis_root_nodes("r1", &[], 8, modules)
                .last()
                .cloned()
                .as_ref(),
        )
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    };
    assert!(!panels(false).contains(&"Modules and Search".to_owned()));
    assert!(panels(true).contains(&"Modules and Search".to_owned()));
    // Redis 6.2 or Valkey without modules: nothing; Valkey's built-in lua module does not count.
    assert!(!has_modules(&report(
        vec![feature(false, Some("missing"))],
        Some(vec!["lua"])
    )));
    assert!(!has_modules(&report(
        vec![feature(false, Some("missing"))],
        None
    )));
    // Neither COMMAND INFO nor MODULE LIST may run: the report cannot tell, so the panel stays.
    let unknown = "Varve cannot tell whether this server has Search: this user may not run COMMAND INFO or MODULE LIST";
    assert!(has_modules(&report(
        vec![feature(false, Some(unknown)), feature(false, Some(unknown))],
        None
    )));
    // Search (or any module feature), or another loaded module.
    assert!(has_modules(&report(vec![feature(true, None)], None)));
    assert!(has_modules(&report(
        vec![feature(false, Some("missing"))],
        Some(vec!["vectorset"])
    )));
}

#[test]
fn quotes_and_escapes_per_engine() {
    assert_eq!(quote_ident(Engine::Postgres, "we\"ird"), "\"we\"\"ird\"");
    assert_eq!(quote_ident(Engine::Mysql, "we`ird"), "`we``ird`");
    let orders = object(ObjectKind::Table, "orders", Some("shop"), Some("sales"));
    assert_eq!(
        qualified_name(Engine::Postgres, &orders),
        "\"sales\".\"orders\""
    );
    assert_eq!(qualified_name(Engine::Mariadb, &orders), "`shop`.`orders`");
    assert_eq!(
        select_rows_sql(Engine::Mysql, &orders, 10),
        "SELECT * FROM `shop`.`orders` LIMIT 10;"
    );
}

#[test]
fn escapes_key_parts_as_encode_uri_component_does() {
    assert_eq!(
        child_key("objects:c1", "db:my db/x"),
        "objects:c1/db%3Amy%20db%2Fx"
    );
    assert_eq!(child_key("p", "é"), "p/%C3%A9");
    assert_eq!(child_key("p", "a-b_c.d!~*'()"), "p/a-b_c.d!~*'()");
}

// The sidebar tree.

fn profile(id: &str, engine: Engine, folder_id: Option<&str>) -> ConnectionProfile {
    ConnectionProfile {
        id: id.into(),
        workspace_id: "personal".into(),
        folder_id: folder_id.map(Into::into),
        name: id.into(),
        color: None,
        sort_order: 0,
        engine,
        host: "localhost".into(),
        port: 5432,
        database: Some("shop".into()),
        username: None,
        environment: Environment::Development,
        tls: TlsSettings::default(),
        ssh: SshSettings::default(),
        options: ConnectionOptions::default(),
        saved_secrets: Vec::new(),
        created_at: 0,
        updated_at: 0,
        version: 1,
    }
}

fn folder(id: &str) -> Folder {
    Folder {
        id: id.into(),
        workspace_id: "personal".into(),
        parent_id: None,
        name: id.into(),
        color: None,
        sort_order: 0,
        created_at: 0,
        updated_at: 0,
        version: 1,
    }
}

fn query(id: &str, connection_id: Option<&str>) -> SavedQuery {
    SavedQuery {
        id: id.into(),
        workspace_id: "personal".into(),
        folder_id: None,
        connection_id: connection_id.map(Into::into),
        database: None,
        name: id.into(),
        sql: "SELECT 1".into(),
        tags: Vec::new(),
        sort_order: 0,
        created_at: 0,
        updated_at: 0,
        version: 1,
    }
}

fn item_labels(items: &[SidebarItem]) -> Vec<String> {
    fn walk(items: &[SidebarItem], level: usize, out: &mut Vec<String>) {
        for item in items {
            let indent = "  ".repeat(level);
            let mark = if !item.expandable {
                ""
            } else if item.expanded {
                " -"
            } else {
                " +"
            };
            let label = match &item.item {
                Item::Folder { folder, .. } => format!("{}{mark}", folder.name),
                Item::Connection { connection, .. } => format!("{}{mark}", connection.name),
                Item::Query { query, .. } => format!("{}{mark}", query.name),
                Item::Object { node, .. } => format!("{}{mark}", node.name()),
                Item::Status { state, .. } => {
                    let status = serde_json::to_value(state)
                        .ok()
                        .and_then(|v| v.get("status").and_then(|s| s.as_str()).map(str::to_owned))
                        .unwrap_or_default();
                    format!("[{status}]")
                }
            };
            out.push(format!("{indent}{label}"));
            walk(&item.children, level + 1, out);
        }
    }
    let mut out = Vec::new();
    walk(items, 0, &mut out);
    out
}

/// A fake catalog: PostgreSQL `pg` and MySQL `my`, each with `shop` and
/// `analytics`. Lists can be held until released.
#[derive(Default)]
struct Fake {
    sessions: Mutex<HashMap<String, SessionInfo>>,
    show_system: bool,
    calls: Mutex<Vec<String>>,
    closed: Mutex<Vec<String>>,
    fail_databases: Mutex<Option<CmdError>>,
    fail_kinds: Mutex<Option<CmdError>>,
    hold: Mutex<Option<Arc<Notify>>>,
}

impl Fake {
    fn open(&self, id: &str, connection_id: &str, engine: Engine, database: &str) -> String {
        let info = SessionInfo {
            id: id.into(),
            connection_id: connection_id.into(),
            engine,
            server: ServerInfo {
                engine,
                version: "18".into(),
                major: 18,
                minor: 0,
                patch: None,
            },
            environment: Environment::Development,
            database: Some(database.into()),
            read_only: false,
            confirm_destructive: false,
            purpose: SessionPurpose::User,
            opened_at: 0,
            encryption: Encryption {
                tls: Some(false),
                mode: varve_driver::TlsMode::Disable,
                password_unencrypted: false,
            },
            identity: String::new(),
            server_identity: None,
        };
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_owned(), info);
        id.to_owned()
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn note(&self, call: String) {
        self.calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(call);
    }

    fn hold_lists(&self) -> Arc<Notify> {
        let notify = Arc::new(Notify::new());
        *self.hold.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&notify));
        notify
    }
}

#[async_trait]
impl CatalogSource for Fake {
    fn session_info(&self, session_id: &str) -> CmdResult<SessionInfo> {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(session_id)
            .cloned()
            .ok_or_else(|| CmdError::NotFound {
                message: "no session".into(),
            })
    }

    fn show_system_objects(&self, _connection_id: &str) -> bool {
        self.show_system
    }

    async fn capabilities(&self, session_id: &str) -> CmdResult<Capabilities> {
        Ok(caps(self.session_info(session_id)?.engine, &[]))
    }

    async fn databases(&self, session_id: &str) -> CmdResult<Vec<ObjectSummary>> {
        self.note(format!("databases {session_id}"));
        if let Some(error) = self
            .fail_databases
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            return Err(error);
        }
        Ok(vec![
            summary(ObjectKind::Database, "shop"),
            summary(ObjectKind::Database, "analytics"),
        ])
    }

    async fn schemas(&self, session_id: &str, database: &str) -> CmdResult<Vec<ObjectSummary>> {
        self.note(format!("schemas {session_id} {database}"));
        Ok(vec![summary_of(object(
            ObjectKind::Schema,
            "public",
            Some(database),
            None,
        ))])
    }

    async fn kinds(
        &self,
        session_id: &str,
        container: &Container,
        include_system: bool,
    ) -> CmdResult<Vec<KindCount>> {
        self.note(format!(
            "kinds {session_id} {} {} system={include_system}",
            container.database.as_deref().unwrap_or("-"),
            container.schema.as_deref().unwrap_or("-")
        ));
        if let Some(error) = self
            .fail_kinds
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            return Err(error);
        }
        Ok(if container.database.is_none() {
            Vec::new()
        } else {
            kinds(&[(ObjectKind::Table, 2)])
        })
    }

    async fn list(
        &self,
        session_id: &str,
        container: &Container,
        kind: ObjectKind,
        _include_system: bool,
    ) -> CmdResult<Vec<ObjectSummary>> {
        let hold = self.hold.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(hold) = hold {
            hold.notified().await;
        }
        self.note(format!("list {session_id}"));
        let database = container.database.as_deref();
        let schema = container.schema.as_deref();
        Ok(vec![
            summary_of(object(kind, "orders", database, schema)),
            summary_of(object(kind, "customers", database, schema)),
        ])
    }

    async fn redis_keyspace(&self, _session_id: &str) -> CmdResult<Vec<RedisDbCount>> {
        Ok(vec![RedisDbCount { db: 0, keys: 5 }])
    }

    async fn redis_has_modules(&self, _session_id: &str) -> bool {
        false
    }

    async fn close_session(&self, session_id: &str) {
        self.closed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(session_id.to_owned());
    }
}

fn loaded(state: Option<ChildState>) -> Vec<ObjNode> {
    match state {
        Some(ChildState::Loaded { nodes }) => nodes,
        other => panic!("expected loaded children, got {other:?}"),
    }
}

fn by_name(nodes: &[ObjNode], name: &str) -> ObjNode {
    nodes
        .iter()
        .find(|n| n.name() == name)
        .cloned()
        .unwrap_or_else(|| panic!("no node {name}"))
}

fn done() -> Step {
    Step::Done {
        lost_sessions: Vec::new(),
    }
}

/// Browses `connection` on a base session `base` of `engine`.
async fn browsed(
    fake: &Fake,
    browser: &ObjectBrowser,
    connection: &str,
    engine: Engine,
    base: &str,
) {
    assert_eq!(
        browser.browse(fake, connection, None).await,
        Step::NeedsSession { database: None }
    );
    let session = fake.open(base, connection, engine, "shop");
    browser.attach(fake, connection, None, &session).await;
    assert_eq!(browser.browse(fake, connection, None).await, done());
}

#[tokio::test]
async fn starts_idle_and_loads_the_root_once_the_connection_has_a_session() {
    let fake = Fake::default();
    let browser = ObjectBrowser::default();
    assert_eq!(browser.root("pg"), ChildState::Idle);
    assert!(!browser.browsing("pg"));
    assert_eq!(
        browser.browse(&fake, "pg", None).await,
        Step::NeedsSession { database: None }
    );
    assert_eq!(
        browser.root("pg"),
        ChildState::Loading {
            message: "Connecting…".into()
        }
    );
    let session = fake.open("s1", "pg", Engine::Postgres, "shop");
    browser.attach(&fake, "pg", None, &session).await;
    assert_eq!(browser.browse(&fake, "pg", None).await, done());
    let ChildState::Loaded { nodes } = browser.root("pg") else {
        panic!("expected the root")
    };
    assert_eq!(names(&nodes), ["shop", "analytics", "Server"]);
    assert!(matches!(&nodes[0], ObjNode::Database { current: true, .. }));
    // Browsing again while loaded does nothing.
    assert_eq!(browser.browse(&fake, "pg", None).await, done());
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|c| c.starts_with("databases"))
            .count(),
        1
    );
    assert!(browser.capabilities("pg").is_some());
}

#[tokio::test]
async fn browses_another_postgres_database_through_a_session_of_its_own() {
    let fake = Fake::default();
    let browser = ObjectBrowser::default();
    browsed(&fake, &browser, "pg", Engine::Postgres, "s1").await;
    let root = loaded(Some(browser.root("pg")));
    let shop = by_name(&root, "shop");
    let analytics = by_name(&root, "analytics");
    // The connection's own database runs on its session.
    assert_eq!(browser.expand(&fake, "pg", shop.key()).await, done());
    // Its schemas, then the database-wide groups the fake reports.
    assert_eq!(
        names(&loaded(browser.children("pg", shop.key()))),
        ["public", "Tables"]
    );
    // Another database needs a session on it.
    assert_eq!(
        browser.expand(&fake, "pg", analytics.key()).await,
        Step::NeedsSession {
            database: Some("analytics".into())
        }
    );
    let other = fake.open("s2", "pg", Engine::Postgres, "analytics");
    browser.attach(&fake, "pg", Some("analytics"), &other).await;
    assert_eq!(browser.expand(&fake, "pg", analytics.key()).await, done());
    let public = by_name(&loaded(browser.children("pg", analytics.key())), "public");
    assert_eq!(browser.expand(&fake, "pg", public.key()).await, done());
    assert!(fake.calls().contains(&"schemas s2 analytics".to_owned()));
    assert!(
        fake.calls()
            .contains(&"kinds s2 analytics public system=false".to_owned())
    );
    assert_eq!(
        browser.session_of(&fake, "pg", Some("analytics")),
        Some("s2".to_owned())
    );
    // Stopping closes the database session, not the connection's own.
    browser.disconnect(&fake, "pg").await;
    assert_eq!(
        *fake.closed.lock().unwrap_or_else(|e| e.into_inner()),
        ["s2"]
    );
    assert_eq!(browser.root("pg"), ChildState::Idle);
}

#[tokio::test]
async fn uses_one_session_for_every_mysql_database() {
    let fake = Fake::default();
    let browser = ObjectBrowser::default();
    browsed(&fake, &browser, "my", Engine::Mysql, "m1").await;
    let root = loaded(Some(browser.root("my")));
    for name in ["shop", "analytics"] {
        let node = by_name(&root, name);
        assert_eq!(browser.expand(&fake, "my", node.key()).await, done());
        assert_eq!(
            names(&loaded(browser.children("my", node.key()))),
            ["Tables"]
        );
    }
    assert!(!fake.calls().iter().any(|c| c.starts_with("schemas")));
}

#[tokio::test]
async fn drops_answers_that_arrive_after_a_disconnect() {
    let fake = Arc::new(Fake::default());
    let browser = Arc::new(ObjectBrowser::default());
    browsed(&fake, &browser, "my", Engine::Mysql, "m1").await;
    let shop = by_name(&loaded(Some(browser.root("my"))), "shop");
    assert_eq!(
        browser.expand(fake.as_ref(), "my", shop.key()).await,
        done()
    );
    let tables = by_name(&loaded(browser.children("my", shop.key())), "Tables");
    let release = fake.hold_lists();
    let load = {
        let (fake, browser, key) = (
            Arc::clone(&fake),
            Arc::clone(&browser),
            tables.key().to_owned(),
        );
        tokio::spawn(async move { browser.expand(fake.as_ref(), "my", &key).await })
    };
    tokio::task::yield_now().await;
    assert!(matches!(
        browser.children("my", tables.key()),
        Some(ChildState::Loading { .. })
    ));
    browser.disconnect(fake.as_ref(), "my").await;
    release.notify_one();
    assert_eq!(load.await.ok(), Some(done()));
    assert_eq!(browser.children("my", tables.key()), None);
    assert_eq!(browser.root("my"), ChildState::Idle);
}

#[tokio::test]
async fn shows_reconnect_required_as_an_error_that_reconnects_on_retry() {
    let fake = Fake::default();
    *fake
        .fail_databases
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(CmdError::ReconnectRequired {
        message: "The connection was edited.".into(),
    });
    let browser = ObjectBrowser::default();
    browser.browse(&fake, "pg", None).await;
    let session = fake.open("s1", "pg", Engine::Postgres, "shop");
    browser.attach(&fake, "pg", None, &session).await;
    browser.browse(&fake, "pg", None).await;
    assert_eq!(
        browser.root("pg"),
        ChildState::Error {
            title: "Reconnect needed".into(),
            message: "The connection was edited.".into(),
            reconnect: true,
        }
    );
    assert_eq!(browser.retry(&fake, "pg", None).await, Step::Reconnect);
}

#[tokio::test]
async fn a_lost_session_is_forgotten_and_the_next_load_asks_for_a_new_one() {
    let fake = Fake::default();
    let browser = ObjectBrowser::default();
    browsed(&fake, &browser, "my", Engine::Mysql, "m1").await;
    let shop = by_name(&loaded(Some(browser.root("my"))), "shop");
    *fake.fail_kinds.lock().unwrap_or_else(|e| e.into_inner()) = Some(CmdError::Session {
        error: crate::sessions::SessionError::NotFound {
            session_id: "m1".into(),
        },
    });
    assert_eq!(
        browser.expand(&fake, "my", shop.key()).await,
        Step::Done {
            lost_sessions: vec!["m1".into()]
        }
    );
    assert!(matches!(
        browser.children("my", shop.key()),
        Some(ChildState::Error {
            reconnect: false,
            ..
        })
    ));
    assert_eq!(
        browser.retry(&fake, "my", Some(shop.key())).await,
        Step::NeedsSession { database: None }
    );
    let session = fake.open("m2", "my", Engine::Mysql, "shop");
    browser.attach(&fake, "my", None, &session).await;
    assert_eq!(browser.expand(&fake, "my", shop.key()).await, done());
    assert_eq!(
        names(&loaded(browser.children("my", shop.key()))),
        ["Tables"]
    );
}

#[tokio::test]
async fn a_cancelled_password_prompt_leaves_the_node_not_connected() {
    let fake = Fake::default();
    let browser = ObjectBrowser::default();
    browsed(&fake, &browser, "pg", Engine::Postgres, "s1").await;
    let analytics = by_name(&loaded(Some(browser.root("pg"))), "analytics");
    browser.expand(&fake, "pg", analytics.key()).await;
    browser.session_cancelled("pg", Some(analytics.key()));
    assert_eq!(
        browser.children("pg", analytics.key()),
        Some(ChildState::Error {
            title: "Not connected".into(),
            message: "The password prompt was cancelled.".into(),
            reconnect: false,
        })
    );
    // The root waiting for the connection's session goes back to idle.
    browser.browse(&fake, "my", None).await;
    browser.session_cancelled("my", None);
    assert_eq!(browser.root("my"), ChildState::Idle);
    assert!(!browser.browsing("my"));
}

#[tokio::test]
async fn refresh_forgets_everything_below_a_node_and_reloads_it() {
    let fake = Fake::default();
    let browser = ObjectBrowser::default();
    browsed(&fake, &browser, "my", Engine::Mysql, "m1").await;
    let shop = by_name(&loaded(Some(browser.root("my"))), "shop");
    browser.expand(&fake, "my", shop.key()).await;
    let tables = by_name(&loaded(browser.children("my", shop.key())), "Tables");
    browser.expand(&fake, "my", tables.key()).await;
    assert_eq!(browser.refresh(&fake, "my", Some(shop.key())).await, done());
    assert_eq!(browser.children("my", tables.key()), None);
    assert_eq!(
        names(&loaded(browser.children("my", shop.key()))),
        ["Tables"]
    );
    // The whole tree.
    assert_eq!(browser.refresh(&fake, "my", None).await, done());
    assert_eq!(browser.children("my", shop.key()), None);
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|c| c.starts_with("databases"))
            .count(),
        2
    );
}

#[tokio::test]
async fn passes_the_system_object_choice_to_the_catalog() {
    let fake = Fake {
        show_system: true,
        ..Fake::default()
    };
    let browser = ObjectBrowser::default();
    browsed(&fake, &browser, "my", Engine::Mysql, "m1").await;
    assert!(browser.include_system(&fake, "my"));
    assert!(
        fake.calls()
            .contains(&"kinds m1 - - system=true".to_owned())
    );
    browser.set_include_system(&fake, "my", false).await;
    assert!(!browser.include_system(&fake, "my"));
    assert_eq!(browser.include_system_choice("my"), Some(false));
    assert!(
        fake.calls()
            .contains(&"kinds m1 - - system=false".to_owned())
    );
}

#[tokio::test]
async fn builds_the_redis_tree_from_the_keyspace() {
    let fake = Fake::default();
    let browser = ObjectBrowser::default();
    browsed(&fake, &browser, "r", Engine::Redis, "r1").await;
    assert_eq!(
        names(&loaded(Some(browser.root("r")))),
        ["Browse keys", "Console", "db0", "Server"]
    );
    assert_eq!(browser.capabilities("r"), None);
}

#[tokio::test]
async fn the_sidebar_shows_a_connect_row_under_a_connection_that_is_not_browsed() {
    let tree = build_tree(&crate::commands::Tree {
        folders: vec![folder("team")],
        connections: vec![profile("pg", Engine::Postgres, Some("team"))],
        queries: vec![query("attached", Some("pg"))],
    });
    let browser = ObjectBrowser::default();
    let expanded: HashSet<String> = ["folder:team", "connection:pg"].map(str::to_owned).into();
    let none = HashSet::new();
    let state = SidebarState {
        expanded: &expanded,
        object_expanded: &none,
        filter: "",
    };
    let items = sidebar_items(&tree, state, &browser);
    // The saved query also sits at the top level, where its folder (none) puts it.
    assert_eq!(
        item_labels(&items),
        ["team -", "  pg -", "    [idle]", "    attached", "attached"]
    );
    let status = &items[0].children[0].children[0];
    assert_eq!(status.key, format!("{}#status", object_root_key("pg")));
    assert!(matches!(
        &items[0].item,
        Item::Folder { connections: 1, .. }
    ));
}

#[tokio::test]
async fn the_sidebar_shows_loading_rows_loaded_objects_errors_and_empty_results() {
    let fake = Fake::default();
    let browser = ObjectBrowser::default();
    let tree = build_tree(&crate::commands::Tree {
        folders: vec![],
        connections: vec![profile("my", Engine::Mysql, None)],
        queries: vec![],
    });
    browsed(&fake, &browser, "my", Engine::Mysql, "m1").await;
    let shop = by_name(&loaded(Some(browser.root("my"))), "shop");
    let expanded: HashSet<String> = ["connection:my".to_owned()].into();
    let mut objects: HashSet<String> = [shop.key().to_owned()].into();
    let rows = |objects: &HashSet<String>, filter: &str| {
        item_labels(&sidebar_items(
            &tree,
            SidebarState {
                expanded: &expanded,
                object_expanded: objects,
                filter,
            },
            &browser,
        ))
    };
    assert_eq!(
        rows(&objects, ""),
        [
            "my -",
            "  shop -",
            "    [loading]",
            "  analytics +",
            "  Server +"
        ]
    );
    let unasked = sidebar_items(
        &tree,
        SidebarState {
            expanded: &expanded,
            object_expanded: &objects,
            filter: "",
        },
        &browser,
    );
    assert!(matches!(
        &unasked[0].children[0].children[0].item,
        Item::Status {
            needs_load: true,
            ..
        }
    ));
    browser.expand(&fake, "my", shop.key()).await;
    let tables = by_name(&loaded(browser.children("my", shop.key())), "Tables");
    objects.insert(tables.key().to_owned());
    browser.expand(&fake, "my", tables.key()).await;
    assert_eq!(
        rows(&objects, ""),
        [
            "my -",
            "  shop -",
            "    Tables -",
            "      orders",
            "      customers",
            "  analytics +",
            "  Server +"
        ]
    );
    // The filter keeps the ancestors of loaded matches, expanded, and loads nothing.
    let closed = HashSet::new();
    assert_eq!(
        rows(&closed, "cust"),
        ["my -", "  shop -", "    Tables -", "      customers"]
    );
    assert_eq!(rows(&closed, "nothing"), Vec::<String>::new());
    // A matching connection keeps its whole subtree, objects as the user left them.
    assert_eq!(
        rows(&closed, "my"),
        ["my -", "  shop +", "  analytics +", "  Server +"]
    );
    // Errors and empty results are status rows.
    *fake.fail_kinds.lock().unwrap_or_else(|e| e.into_inner()) = Some(CmdError::Invalid {
        message: "nope".into(),
    });
    let analytics = by_name(&loaded(Some(browser.root("my"))), "analytics");
    browser.expand(&fake, "my", analytics.key()).await;
    let open: HashSet<String> = [analytics.key().to_owned()].into();
    assert!(rows(&open, "").contains(&"    [error]".to_owned()));
}

#[test]
fn collapsing_closes_everything_open_below() {
    let tree = build_tree(&crate::commands::Tree {
        folders: vec![folder("team")],
        connections: vec![profile("pg", Engine::Postgres, Some("team"))],
        queries: vec![],
    });
    let root = object_root_key("pg");
    let db = child_key(&root, "db:shop");
    let tables = child_key(&db, "g:table");
    let expanded: HashSet<String> = ["folder:team", "connection:pg"].map(str::to_owned).into();
    let objects: HashSet<String> =
        [db.clone(), tables.clone(), "objects:other/x".to_owned()].into();
    assert_eq!(
        collapse_plan(&tree, "folder:team", &expanded, &objects),
        CollapsePlan {
            workspace: vec!["folder:team".into(), "connection:pg".into()],
            objects: {
                let mut keys = vec![db.clone(), tables.clone()];
                keys.sort();
                keys
            },
        }
    );
    assert_eq!(
        collapse_plan(&tree, &db, &expanded, &objects),
        CollapsePlan {
            workspace: vec![],
            objects: {
                let mut keys = vec![db.clone(), tables];
                keys.sort();
                keys
            },
        }
    );
}

// Menus.

fn ids(items: &[super::menu::MenuItem]) -> Vec<ObjectAction> {
    items.iter().map(|i| i.id).collect()
}

#[test]
fn offers_the_object_browser_entries_per_node() {
    let root = object_root_key("pg");
    let database = ObjNode::Database {
        key: child_key(&root, "db:shop"),
        connection_id: "pg".into(),
        name: "shop".into(),
        summary: summary(ObjectKind::Database, "shop"),
        current: true,
    };
    assert_eq!(
        ids(&object_menu(&database)),
        [
            ObjectAction::Overview,
            ObjectAction::Refresh,
            ObjectAction::CopyName
        ]
    );
    assert!(object_menu(&database)[2].separator_before);
    let mut orders = summary_of(object(
        ObjectKind::Table,
        "orders",
        Some("shop"),
        Some("public"),
    ));
    orders.has_children = true;
    let table = ObjNode::Object {
        key: "t".into(),
        connection_id: "pg".into(),
        name: "orders".into(),
        summary: orders,
    };
    let menu = object_menu(&table);
    assert_eq!(
        ids(&menu),
        [
            ObjectAction::CopyName,
            ObjectAction::CopyQualified,
            ObjectAction::Refresh
        ]
    );
    assert!(!menu[0].separator_before);
    assert_eq!(
        copy_text(Engine::Postgres, &table, ObjectAction::CopyQualified).as_deref(),
        Some("\"public\".\"orders\"")
    );
    assert_eq!(
        copy_text(Engine::Postgres, &table, ObjectAction::CopyName).as_deref(),
        Some("orders")
    );
    assert_eq!(
        copy_text(Engine::Postgres, &database, ObjectAction::CopyName).as_deref(),
        Some("shop")
    );
    let function = ObjNode::Object {
        key: "f".into(),
        connection_id: "pg".into(),
        name: "f".into(),
        summary: summary(ObjectKind::Function, "f"),
    };
    // No scope, no children: only its name to copy.
    assert_eq!(ids(&object_menu(&function)), [ObjectAction::CopyName]);
    assert!(!object_menu(&function)[0].separator_before);
}

#[test]
fn opens_databases_and_schemas_as_an_overview_and_tables_as_data() {
    let database = ObjNode::Database {
        key: "d".into(),
        connection_id: "pg".into(),
        name: "shop".into(),
        summary: summary(ObjectKind::Database, "shop"),
        current: false,
    };
    assert_eq!(default_action(&database), Some(ObjectAction::Overview));
    let view = ObjNode::Object {
        key: "v".into(),
        connection_id: "pg".into(),
        name: "v".into(),
        summary: summary(ObjectKind::View, "v"),
    };
    assert_eq!(default_action(&view), Some(ObjectAction::Data));
    let sequence = ObjNode::Object {
        key: "s".into(),
        connection_id: "pg".into(),
        name: "s".into(),
        summary: summary(ObjectKind::Sequence, "s"),
    };
    assert_eq!(default_action(&sequence), Some(ObjectAction::Open));
    // A double click opens a row that can open, but runs a real object's action.
    assert!(double_click_expands(true, None));
    assert!(double_click_expands(true, Some(&database)));
    assert!(!double_click_expands(true, Some(&view)));
    assert!(!double_click_expands(false, None));
}

// The overview.

fn overview_summary(kind: ObjectKind, name: &str) -> ObjectSummary {
    summary_of(object(kind, name, Some("shop"), Some("public")))
}

fn sample_rows() -> Vec<super::overview::OverviewRow> {
    let mut active = overview_summary(ObjectKind::View, "active_customers");
    active.comment = Some("Customers who bought this year".into());
    let mut orders = overview_summary(ObjectKind::Table, "orders");
    orders.row_estimate = Some(4_100_000);
    orders.size_bytes = Some(900 * 1024 * 1024);
    let mut daily = overview_summary(ObjectKind::MaterializedView, "daily_revenue");
    daily.size_bytes = Some(2048);
    let mut lines = overview_summary(ObjectKind::Table, "order_lines");
    lines.row_estimate = Some(18_000_000);
    lines.size_bytes = Some(3 * 1024 * 1024 * 1024);
    let mut f = overview_summary(ObjectKind::Function, "f");
    f.object.signature = Some("integer".into());
    overview_rows(vec![
        active,
        orders,
        daily,
        lines,
        f,
        overview_summary(ObjectKind::Table, "archive"),
    ])
}

fn row_names(rows: &[super::overview::OverviewRow]) -> Vec<&str> {
    rows.iter().map(|r| r.name.as_str()).collect()
}

#[test]
fn starts_on_public_else_the_first_user_schema() {
    let pg_catalog = system(summary(ObjectKind::Schema, "pg_catalog"));
    let sales = summary(ObjectKind::Schema, "sales");
    let public = summary(ObjectKind::Schema, "public");
    assert_eq!(
        default_schema(&[pg_catalog.clone(), sales.clone(), public]).as_deref(),
        Some("public")
    );
    assert_eq!(
        default_schema(&[pg_catalog.clone(), sales]).as_deref(),
        Some("sales")
    );
    assert_eq!(default_schema(&[pg_catalog]).as_deref(), Some("pg_catalog"));
    assert_eq!(default_schema(&[]), None);
}

#[test]
fn starts_on_the_session_default_database_else_the_first_user_database() {
    let dbs = [
        system(summary(ObjectKind::Database, "mysql")),
        summary(ObjectKind::Database, "shop"),
        summary(ObjectKind::Database, "crm"),
    ];
    assert_eq!(default_database(&dbs, Some("crm")).as_deref(), Some("crm"));
    assert_eq!(default_database(&dbs, None).as_deref(), Some("shop"));
    assert_eq!(
        default_database(&dbs, Some("gone")).as_deref(),
        Some("shop")
    );
}

#[test]
fn lists_each_present_kind_once_tables_first_never_schemas_or_databases() {
    assert_eq!(
        overview_kinds(&kinds(&[
            (ObjectKind::Function, 3),
            (ObjectKind::View, 1),
            (ObjectKind::Table, 2),
            (ObjectKind::Schema, 4),
            (ObjectKind::Sequence, 0),
        ])),
        [ObjectKind::Table, ObjectKind::View, ObjectKind::Function]
    );
}

#[test]
fn sorts_by_kind_then_name_by_default_tables_first() {
    let mut rows = sample_rows();
    sort_rows(&mut rows, SortState::default());
    assert_eq!(
        row_names(&rows),
        [
            "archive",
            "order_lines",
            "orders",
            "active_customers",
            "daily_revenue",
            "f(integer)"
        ]
    );
}

#[test]
fn sorts_numbers_with_unknown_values_last_in_both_directions() {
    let sorted = |column, descending| {
        let mut rows = sample_rows();
        sort_rows(&mut rows, SortState { column, descending });
        row_names(&rows)
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        sorted(SortColumn::Rows, true)[..2],
        ["order_lines", "orders"]
    );
    let ascending = sorted(SortColumn::Size, false);
    assert_eq!(ascending[..3], ["daily_revenue", "orders", "order_lines"]);
    assert_eq!(
        ascending[3..],
        ["archive", "active_customers", "f(integer)"]
    );
    let descending = sorted(SortColumn::Size, true);
    assert_eq!(descending[..3], ["order_lines", "orders", "daily_revenue"]);
    assert_eq!(
        descending[3..],
        ["archive", "active_customers", "f(integer)"]
    );
}

#[test]
fn filters_by_name_or_comment_and_by_kind() {
    let rows = sample_rows();
    let filter = |text: &str, kinds: &[ObjectKind]| {
        let applied = OverviewFilter {
            text: text.to_owned(),
            kinds: kinds.iter().copied().collect(),
        };
        row_names(&filter_rows(&rows, &applied))
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(filter("ORDER", &[]), ["orders", "order_lines"]);
    assert_eq!(filter("this year", &[]), ["active_customers"]);
    assert_eq!(
        filter("", &[ObjectKind::View, ObjectKind::MaterializedView]),
        ["active_customers", "daily_revenue"]
    );
}

#[test]
fn offers_one_chip_per_kind_with_counts_in_display_order() {
    let chips: Vec<String> = kind_chips(&sample_rows())
        .iter()
        .map(|c| format!("{} {}", c.label, c.count))
        .collect();
    assert_eq!(
        chips,
        ["Tables 3", "Views 1", "Materialized views 1", "Functions 1"]
    );
}

#[test]
fn reads_row_and_size_estimates_and_formats_sizes() {
    let rows = sample_rows();
    let orders = rows.iter().find(|r| r.name == "orders").cloned();
    assert_eq!(orders.as_ref().and_then(|r| r.rows), Some(4_100_000));
    assert_eq!(
        orders.as_ref().map(|r| r.size_text.as_str()),
        Some("900.0 MiB")
    );
    assert_eq!(
        rows.iter()
            .find(|r| r.name == "archive")
            .and_then(|r| r.rows),
        None
    );
    assert_eq!(format_bytes(Some(512)), "512 B");
    assert_eq!(format_bytes(Some(16 * 1024)), "16.0 KiB");
    assert_eq!(format_bytes(None), "");
    let node = orders.map(|row| row_node("pg", &row));
    assert!(
        matches!(&node, Some(ObjNode::Object { summary, .. }) if summary.object.name == "orders")
    );
}

#[test]
fn ignores_chosen_kinds_that_are_no_longer_in_the_list() {
    let tables_only: Vec<_> = sample_rows()
        .into_iter()
        .filter(|r| r.kind == ObjectKind::Table)
        .collect();
    let view: BTreeSet<ObjectKind> = [ObjectKind::View].into();
    assert!(effective_kinds(&view, &tables_only).is_empty());
    let both: BTreeSet<ObjectKind> = [ObjectKind::View, ObjectKind::Table].into();
    assert_eq!(
        effective_kinds(&both, &tables_only),
        [ObjectKind::Table].into()
    );
    let applied = OverviewFilter {
        text: String::new(),
        kinds: effective_kinds(&view, &tables_only),
    };
    assert_eq!(filter_rows(&tables_only, &applied).len(), 3);
}

#[tokio::test]
async fn keeps_a_listing_and_shows_it_sorted_and_filtered() {
    let fake = Fake::default();
    fake.open("m1", "my", Engine::Mysql, "shop");
    let overviews = Overviews::default();
    let shop = Container {
        database: Some("shop".into()),
        schema: None,
        parent: None,
    };
    let id = overviews
        .list(&fake, "m1", &shop, false, None)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let view = overviews
        .view(id, SortState::default(), &OverviewFilter::default())
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(view.total, 2);
    assert_eq!(row_names(&view.rows), ["customers", "orders"]);
    let filtered = overviews
        .view(
            id,
            SortState {
                column: SortColumn::Name,
                descending: true,
            },
            &OverviewFilter {
                text: "ord".into(),
                kinds: [ObjectKind::View].into(),
            },
        )
        .unwrap_or_else(|e| panic!("{e}"));
    // The view kind is not in the listing, so it does not hide everything.
    assert!(filtered.kinds.is_empty());
    assert_eq!(row_names(&filtered.rows), ["orders"]);
    let again = overviews
        .list(&fake, "m1", &shop, false, Some(id))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(matches!(
        overviews.view(id, SortState::default(), &OverviewFilter::default()),
        Err(CmdError::NotFound { .. })
    ));
    overviews.forget(again);
    assert!(
        overviews
            .view(again, SortState::default(), &OverviewFilter::default())
            .is_err()
    );
}

#[tokio::test]
async fn tells_the_listener_when_a_load_starts_and_ends() {
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let browser = {
        let seen = Arc::clone(&seen);
        ObjectBrowser::with_listener(Box::new(move |id| {
            seen.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(id.to_owned());
        }))
    };
    let fake = Fake::default();
    browsed(&fake, &browser, "my", Engine::Mysql, "m1").await;
    // Connecting, then loading and loaded.
    assert_eq!(
        *seen.lock().unwrap_or_else(|e| e.into_inner()),
        ["my", "my", "my"]
    );
    browser.disconnect(&fake, "my").await;
    assert_eq!(seen.lock().unwrap_or_else(|e| e.into_inner()).len(), 4);
}

#[tokio::test]
async fn prepares_a_mysql_overview_on_the_session_default_database() {
    let fake = Fake::default();
    fake.open("m1", "my", Engine::Mysql, "analytics");
    let browser = ObjectBrowser::default();
    let prepared = prepare_overview(&fake, &browser, "my", "m1", None)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    let Prepared::Ready {
        session_id,
        database,
        picker_label,
        choices,
        choice,
        capabilities,
        ..
    } = prepared
    else {
        panic!("expected ready, got {prepared:?}")
    };
    assert_eq!(session_id, "m1");
    assert_eq!(database, None);
    assert_eq!(picker_label, "Database");
    assert_eq!(
        choices.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["shop", "analytics"]
    );
    assert_eq!(choice.as_deref(), Some("analytics"));
    assert!(capabilities.is_some());
    assert_eq!(
        overview_container(None, "shop"),
        Container {
            database: Some("shop".into()),
            schema: None,
            parent: None
        }
    );
}

#[tokio::test]
async fn prepares_a_postgres_overview_on_another_database_through_its_session() {
    let fake = Fake::default();
    let browser = ObjectBrowser::default();
    browsed(&fake, &browser, "pg", Engine::Postgres, "s1").await;
    // The connection's own database lists on its session.
    let own = prepare_overview(&fake, &browser, "pg", "s1", Some("shop"))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(matches!(&own, Prepared::Ready { session_id, choice, .. }
        if session_id == "s1" && choice.as_deref() == Some("public")));
    // Another database needs a session on it first.
    assert_eq!(
        prepare_overview(&fake, &browser, "pg", "s1", Some("analytics"))
            .await
            .ok(),
        Some(Prepared::NeedsSession {
            database: "analytics".into()
        })
    );
    let other = fake.open("s2", "pg", Engine::Postgres, "analytics");
    browser.attach(&fake, "pg", Some("analytics"), &other).await;
    let ready = prepare_overview(&fake, &browser, "pg", "s1", Some("analytics"))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        matches!(&ready, Prepared::Ready { session_id, database, picker_label, .. }
        if session_id == "s2" && database.as_deref() == Some("analytics") && *picker_label == "Schema")
    );
    assert_eq!(
        overview_container(Some("analytics"), "public")
            .schema
            .as_deref(),
        Some("public")
    );
}

#[tokio::test]
async fn a_session_lost_elsewhere_is_opened_again_on_the_next_load() {
    let fake = Fake::default();
    let browser = ObjectBrowser::default();
    browsed(&fake, &browser, "pg", Engine::Postgres, "s1").await;
    let analytics = by_name(&loaded(Some(browser.root("pg"))), "analytics");
    browser.expand(&fake, "pg", analytics.key()).await;
    let other = fake.open("s2", "pg", Engine::Postgres, "analytics");
    browser.attach(&fake, "pg", Some("analytics"), &other).await;
    assert_eq!(
        browser.session_of(&fake, "pg", Some("analytics")),
        Some("s2".into())
    );
    // The overview lost it.
    browser.session_gone("pg", "s2");
    assert_eq!(browser.session_of(&fake, "pg", Some("analytics")), None);
    // The connection's own.
    browser.session_gone("pg", "s1");
    assert_eq!(browser.session_of(&fake, "pg", None), None);
    assert!(
        matches!(browser.root("pg"), ChildState::Loaded { .. }),
        "the tree stays"
    );
}

#[test]
fn steps_serialize_in_camel_case() {
    let done = Step::Done {
        lost_sessions: vec!["s1".into()],
    };
    assert_eq!(
        serde_json::to_value(done).ok(),
        Some(serde_json::json!({ "step": "done", "lostSessions": ["s1"] }))
    );
    assert_eq!(
        serde_json::to_value(Step::NeedsSession {
            database: Some("analytics".into())
        })
        .ok(),
        Some(serde_json::json!({ "step": "needsSession", "database": "analytics" }))
    );
}
