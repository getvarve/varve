//! The object trees under the connections in the sidebar: what is loaded,
//! what is loading or failed, and the sessions the catalog calls run on.
//!
//! Moved out of the Vue UI (`packages/ui/src/components/tree/objectBrowser.ts`).
//! A native interface draws what [`ObjectBrowser`] holds and answers the
//! [`Step`]s it returns: open a session (the interface asks for secrets),
//! or reconnect. The connection's own session (the one the query editor
//! runs on) serves its tree; PostgreSQL browses each other database through
//! a session of its own, which this browser closes again.
//!
//! Every load remembers the generation of its browser and a token of its
//! own: an answer that arrives after a disconnect, or after a newer load of
//! the same node, is dropped.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use async_trait::async_trait;
use serde::Serialize;
use varve_catalog::{Capabilities, Container, KindCount, ObjectKind, ObjectSummary};
use varve_core::Engine;

use super::nodes::{
    ObjNode, RedisDbCount, SqlRoot, database_children, group_children, has_modules,
    object_children, object_root_key, redis_root_nodes, schema_children, sql_root_nodes,
};
use crate::commands::{CmdError, Services};

type CmdResult<T> = Result<T, CmdError>;
use crate::present::present_error;
use crate::query_runs::is_lost_session;
use crate::sessions::SessionInfo;

/// The loading state of a node's children (or of a connection's tree).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum ChildState {
    /// Not browsing yet.
    Idle,
    /// Loading.
    Loading {
        /// `Connecting…` or `Loading…`.
        message: String,
    },
    /// The load failed.
    Error {
        /// A few words.
        title: String,
        /// What happened, with the server's code and detail.
        message: String,
        /// The fix is a new session (the connection was edited).
        reconnect: bool,
    },
    /// Loaded.
    Loaded {
        /// The children, in order.
        nodes: Vec<ObjNode>,
    },
}

impl ChildState {
    fn loading(message: &str) -> Self {
        Self::Loading {
            message: message.to_owned(),
        }
    }

    fn failed(error: &CmdError) -> Self {
        let presented = present_error(error);
        let extra: Vec<&str> = [presented.code.as_deref(), presented.detail.as_deref()]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect();
        let message = if extra.is_empty() {
            presented.message
        } else {
            format!("{} ({})", presented.message, extra.join(" · "))
        };
        Self::Error {
            title: presented.title,
            message,
            reconnect: matches!(error, CmdError::ReconnectRequired { .. }),
        }
    }

    fn is_active(&self) -> bool {
        matches!(self, Self::Loading { .. } | Self::Loaded { .. })
    }
}

/// What the interface has to do before a call can go on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "step", rename_all = "camelCase")]
pub enum Step {
    /// Nothing: the state is up to date (read it again).
    #[serde(rename_all = "camelCase")]
    Done {
        /// Sessions the server no longer knows: the interface forgets them
        /// (the connection's own session included), so the next call opens
        /// a new one.
        lost_sessions: Vec<String>,
    },
    /// Open a session and hand it to [`ObjectBrowser::attach`], then call
    /// again. `database`: `None` for the connection's own session, or the
    /// PostgreSQL database to open one on.
    #[serde(rename_all = "camelCase")]
    NeedsSession {
        /// The database, or `None` for the connection's session.
        database: Option<String>,
    },
    /// The connection was edited since its session opened: close its
    /// session, open a new one and browse again.
    Reconnect,
}

impl Step {
    fn done() -> Self {
        Self::Done {
            lost_sessions: Vec::new(),
        }
    }
}

/// What the browser reads the catalog through: [`Services`] in the app,
/// a fake in tests.
#[async_trait]
pub trait CatalogSource: Send + Sync {
    /// The session's engine, database and server.
    fn session_info(&self, session_id: &str) -> CmdResult<SessionInfo>;
    /// The profile's "show system objects" option.
    fn show_system_objects(&self, connection_id: &str) -> bool;
    /// What the server can do.
    async fn capabilities(&self, session_id: &str) -> CmdResult<Capabilities>;
    /// The databases.
    async fn databases(&self, session_id: &str) -> CmdResult<Vec<ObjectSummary>>;
    /// The schemas of a PostgreSQL database.
    async fn schemas(&self, session_id: &str, database: &str) -> CmdResult<Vec<ObjectSummary>>;
    /// The kinds in a container, with their counts.
    async fn kinds(
        &self,
        session_id: &str,
        container: &Container,
        include_system: bool,
    ) -> CmdResult<Vec<KindCount>>;
    /// The objects of one kind in a container.
    async fn list(
        &self,
        session_id: &str,
        container: &Container,
        kind: ObjectKind,
        include_system: bool,
    ) -> CmdResult<Vec<ObjectSummary>>;
    /// Redis key counts per database.
    async fn redis_keyspace(&self, session_id: &str) -> CmdResult<Vec<RedisDbCount>>;
    /// Whether the Redis server has a module or Search (`true` when that
    /// cannot be read: the panel says itself what it cannot tell).
    async fn redis_has_modules(&self, session_id: &str) -> bool;
    /// Closes a session this browser opened (a failed close counts as
    /// closed).
    async fn close_session(&self, session_id: &str);
}

#[async_trait]
impl CatalogSource for Services {
    fn session_info(&self, session_id: &str) -> CmdResult<SessionInfo> {
        Self::session_info(self, session_id)
    }

    fn show_system_objects(&self, connection_id: &str) -> bool {
        self.records
            .connection(connection_id)
            .is_ok_and(|p| p.options.show_system_objects)
    }

    async fn capabilities(&self, session_id: &str) -> CmdResult<Capabilities> {
        self.catalog_capabilities(session_id).await
    }

    async fn databases(&self, session_id: &str) -> CmdResult<Vec<ObjectSummary>> {
        self.catalog_databases(session_id).await
    }

    async fn schemas(&self, session_id: &str, database: &str) -> CmdResult<Vec<ObjectSummary>> {
        self.catalog_schemas(session_id, database).await
    }

    async fn kinds(
        &self,
        session_id: &str,
        container: &Container,
        include_system: bool,
    ) -> CmdResult<Vec<KindCount>> {
        self.catalog_kinds(session_id, container, Some(include_system))
            .await
    }

    async fn list(
        &self,
        session_id: &str,
        container: &Container,
        kind: ObjectKind,
        include_system: bool,
    ) -> CmdResult<Vec<ObjectSummary>> {
        self.catalog_list(session_id, container, kind, Some(include_system))
            .await
    }

    async fn redis_keyspace(&self, session_id: &str) -> CmdResult<Vec<RedisDbCount>> {
        Ok(Services::redis_keyspace(self, session_id)
            .await?
            .into_iter()
            .map(|d| RedisDbCount {
                db: d.db,
                keys: d.keys,
            })
            .collect())
    }

    async fn redis_has_modules(&self, session_id: &str) -> bool {
        self.redis_modules(session_id)
            .await
            .map_or(true, |report| has_modules(&report))
    }

    async fn close_session(&self, session_id: &str) {
        // A session that is already gone is closed as far as the tree goes.
        let _ = Services::close_session(self, session_id).await;
    }
}

/// The tree state of one connection.
#[derive(Debug)]
struct Browser {
    /// Bumped by disconnect: answers of an older generation are dropped.
    generation: u64,
    root: ChildState,
    /// The connection's own session.
    base: Option<String>,
    /// PostgreSQL: sessions this browser opened on other databases.
    databases: HashMap<String, String>,
    capabilities: Option<Capabilities>,
    /// Show system objects; `None` follows the connection option.
    include_system: Option<bool>,
    loads: HashMap<String, ChildState>,
    /// The newest load per key.
    tokens: HashMap<String, u64>,
    /// The root waits for the connection's session (`Connecting…`).
    root_waits: bool,
    /// Nodes whose load waits for a session on their database.
    waiting: HashSet<String>,
}

impl Browser {
    fn new(generation: u64, include_system: Option<bool>) -> Self {
        Self {
            generation,
            root: ChildState::Idle,
            base: None,
            databases: HashMap::new(),
            capabilities: None,
            include_system,
            loads: HashMap::new(),
            tokens: HashMap::new(),
            root_waits: false,
            waiting: HashSet::new(),
        }
    }

    /// Every node loaded so far (root nodes, section tools, loaded children).
    fn loaded_nodes(&self) -> Vec<&ObjNode> {
        fn add<'a>(out: &mut Vec<&'a ObjNode>, nodes: &'a [ObjNode]) {
            for node in nodes {
                out.push(node);
                if let ObjNode::Section { children, .. } = node {
                    add(out, children);
                }
            }
        }
        let mut out = Vec::new();
        if let ChildState::Loaded { nodes } = &self.root {
            add(&mut out, nodes);
        }
        for state in self.loads.values() {
            if let ChildState::Loaded { nodes } = state {
                add(&mut out, nodes);
            }
        }
        out
    }

    fn node(&self, key: &str) -> Option<ObjNode> {
        self.loaded_nodes()
            .into_iter()
            .find(|n| n.key() == key)
            .cloned()
    }

    /// Drops loaded children of `key` and everything below it.
    fn forget_below(&mut self, key: &str, include_self: bool) {
        let prefix = format!("{key}/");
        let gone = |k: &String| k.starts_with(&prefix) || (include_self && k == key);
        self.loads.retain(|k, _| !gone(k));
        self.tokens.retain(|k, _| !gone(k));
        self.waiting.retain(|k| !gone(k));
    }

    /// Forgets a session the server no longer knows.
    fn drop_session(&mut self, session_id: &str) {
        if self.base.as_deref() == Some(session_id) {
            self.base = None;
        }
        self.databases.retain(|_, id| id != session_id);
    }

    /// The session for `database`, or the database to open one on.
    fn session_for(
        &self,
        source: &dyn CatalogSource,
        database: Option<&str>,
    ) -> Result<String, Option<String>> {
        let Some(base) = &self.base else {
            return Err(None);
        };
        let Some(database) = database else {
            return Ok(base.clone());
        };
        let info = source.session_info(base);
        let other = info.as_ref().is_ok_and(|info| {
            info.engine == Engine::Postgres && info.database.as_deref() != Some(database)
        });
        if !other {
            return Ok(base.clone());
        }
        self.databases
            .get(database)
            .cloned()
            .ok_or_else(|| Some(database.to_owned()))
    }
}

#[derive(Debug, Default)]
struct Inner {
    browsers: HashMap<String, Browser>,
    generations: u64,
    tokens: u64,
}

/// Called with a connection id when its tree changed, so the interface
/// draws it again (a load started, finished or was dropped).
pub type ChangeListener = Box<dyn Fn(&str) + Send + Sync>;

/// The object trees of every connection in the sidebar.
#[derive(Default)]
pub struct ObjectBrowser {
    inner: Mutex<Inner>,
    listener: Option<ChangeListener>,
}

impl std::fmt::Debug for ObjectBrowser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObjectBrowser")
            .field("inner", &self.inner)
            .field("listener", &self.listener.is_some())
            .finish()
    }
}

impl ObjectBrowser {
    /// A browser that tells `listener` about every change of a tree. The
    /// listener runs without the browser's lock held.
    #[must_use]
    pub fn with_listener(listener: ChangeListener) -> Self {
        Self {
            inner: Mutex::default(),
            listener: Some(listener),
        }
    }

    fn changed(&self, connection_id: &str) {
        if let Some(listener) = &self.listener {
            listener(connection_id);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A panic under the lock leaves state that is still consistent:
        // every change is one assignment.
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The tree of a connection (`Idle` while not browsed).
    pub fn root(&self, connection_id: &str) -> ChildState {
        self.lock()
            .browsers
            .get(connection_id)
            .map_or(ChildState::Idle, |b| b.root.clone())
    }

    /// The children of a node; `None` when not asked for yet.
    pub fn children(&self, connection_id: &str, key: &str) -> Option<ChildState> {
        self.lock()
            .browsers
            .get(connection_id)
            .and_then(|b| b.loads.get(key).cloned())
    }

    /// What the server of a browsed connection can do.
    pub fn capabilities(&self, connection_id: &str) -> Option<Capabilities> {
        self.lock()
            .browsers
            .get(connection_id)
            .and_then(|b| b.capabilities.clone())
    }

    /// True while a connection's objects are browsed (loading, loaded or
    /// failed).
    pub fn browsing(&self, connection_id: &str) -> bool {
        self.lock()
            .browsers
            .get(connection_id)
            .is_some_and(|b| b.root != ChildState::Idle)
    }

    /// Whether a connection's tree shows system objects: the choice made
    /// for this app run, else the connection's option.
    pub fn include_system(&self, source: &dyn CatalogSource, connection_id: &str) -> bool {
        let chosen = self
            .lock()
            .browsers
            .get(connection_id)
            .and_then(|b| b.include_system);
        chosen.unwrap_or_else(|| source.show_system_objects(connection_id))
    }

    /// A loaded node of a connection's tree.
    pub fn node(&self, connection_id: &str, key: &str) -> Option<ObjNode> {
        self.lock()
            .browsers
            .get(connection_id)
            .and_then(|b| b.node(key))
    }

    /// The session a node's catalog calls run on, when it is open: the
    /// connection's own, or (PostgreSQL) the one on the node's database.
    pub fn session_of(
        &self,
        source: &dyn CatalogSource,
        connection_id: &str,
        database: Option<&str>,
    ) -> Option<String> {
        self.lock()
            .browsers
            .get(connection_id)
            .and_then(|b| b.session_for(source, database).ok())
    }

    /// Hands the browser a session the interface opened after
    /// [`Step::NeedsSession`]: the connection's own (`database` `None`) or
    /// one on a PostgreSQL database. A session for a connection that is
    /// not browsed (disconnected meanwhile) is closed.
    pub async fn attach(
        &self,
        source: &dyn CatalogSource,
        connection_id: &str,
        database: Option<&str>,
        session_id: &str,
    ) {
        let orphan = {
            let mut inner = self.lock();
            let generations = inner.generations;
            match database {
                None => {
                    let browser = inner
                        .browsers
                        .entry(connection_id.to_owned())
                        .or_insert_with(|| Browser::new(generations, None));
                    browser.base = Some(session_id.to_owned());
                    None
                }
                Some(database) => match inner.browsers.get_mut(connection_id) {
                    Some(browser) => {
                        let previous = browser
                            .databases
                            .insert(database.to_owned(), session_id.to_owned());
                        previous.filter(|p| p != session_id)
                    }
                    None => Some(session_id.to_owned()),
                },
            }
        };
        if let Some(orphan) = orphan {
            source.close_session(&orphan).await;
        }
    }

    /// Starts browsing a connection, or does nothing while it loads or is
    /// loaded. `include_system`: the system object choice of a new browser
    /// (`None`: the connection's option).
    pub async fn browse(
        &self,
        source: &dyn CatalogSource,
        connection_id: &str,
        include_system: Option<bool>,
    ) -> Step {
        {
            let mut inner = self.lock();
            inner.generations += 1;
            let generation = inner.generations;
            let browser = inner
                .browsers
                .entry(connection_id.to_owned())
                .or_insert_with(|| Browser::new(generation, include_system));
            if browser.root.is_active() && !browser.root_waits {
                return Step::done();
            }
            browser.generation = generation;
        }
        self.load_root(source, connection_id).await
    }

    async fn load_root(&self, source: &dyn CatalogSource, connection_id: &str) -> Step {
        let (generation, session_id) = {
            let mut inner = self.lock();
            let Some(browser) = inner.browsers.get_mut(connection_id) else {
                return Step::done();
            };
            let Some(base) = browser.base.clone() else {
                browser.root = ChildState::loading("Connecting…");
                browser.root_waits = true;
                drop(inner);
                self.changed(connection_id);
                return Step::NeedsSession { database: None };
            };
            browser.root_waits = false;
            browser.root = ChildState::loading("Loading…");
            (browser.generation, base)
        };
        self.changed(connection_id);
        let include_system = self.include_system(source, connection_id);
        let loaded = Self::fetch_root(source, connection_id, &session_id, include_system).await;
        let step = {
            let mut inner = self.lock();
            let Some(browser) = inner
                .browsers
                .get_mut(connection_id)
                .filter(|b| b.generation == generation)
            else {
                return Step::done();
            };
            match loaded {
                Ok((nodes, capabilities)) => {
                    browser.capabilities = capabilities;
                    browser.root = ChildState::Loaded { nodes };
                    Step::done()
                }
                Err(error) => Self::fail(browser, None, &error, &session_id),
            }
        };
        self.changed(connection_id);
        step
    }

    async fn fetch_root(
        source: &dyn CatalogSource,
        connection_id: &str,
        session_id: &str,
        include_system: bool,
    ) -> CmdResult<(Vec<ObjNode>, Option<Capabilities>)> {
        let session = source.session_info(session_id)?;
        if session.engine == Engine::Redis {
            let keyspace = source.redis_keyspace(session_id).await?;
            let modules = source.redis_has_modules(session_id).await;
            let nodes = redis_root_nodes(connection_id, &keyspace, session.server.major, modules);
            return Ok((nodes, None));
        }
        let server = Container::default();
        let (capabilities, databases, server_kinds) = tokio::try_join!(
            source.capabilities(session_id),
            source.databases(session_id),
            source.kinds(session_id, &server, include_system),
        )?;
        let nodes = sql_root_nodes(&SqlRoot {
            connection_id,
            engine: session.engine,
            capabilities: &capabilities,
            databases: &databases,
            server_kinds: &server_kinds,
            current_database: session.database.as_deref(),
            include_system,
        });
        Ok((nodes, Some(capabilities)))
    }

    /// Records a failed load; `key` `None` is the root.
    fn fail(browser: &mut Browser, key: Option<&str>, error: &CmdError, session_id: &str) -> Step {
        let state = ChildState::failed(error);
        match key {
            None => browser.root = state,
            Some(key) => {
                browser.loads.insert(key.to_owned(), state);
            }
        }
        if is_lost_session(error) {
            browser.drop_session(session_id);
            return Step::Done {
                lost_sessions: vec![session_id.to_owned()],
            };
        }
        Step::done()
    }

    /// Loads the children of an expandable node unless they are loaded or
    /// loading (a failed load is tried again).
    pub async fn expand(&self, source: &dyn CatalogSource, connection_id: &str, key: &str) -> Step {
        let (node, generation, token, session_id) = {
            let mut inner = self.lock();
            inner.tokens += 1;
            let token = inner.tokens;
            let Some(browser) = inner.browsers.get_mut(connection_id) else {
                return Step::done();
            };
            if !matches!(browser.root, ChildState::Loaded { .. }) {
                return Step::done();
            }
            let Some(node) = browser.node(key) else {
                return Step::done();
            };
            if !node.expandable() || matches!(node, ObjNode::Section { .. }) {
                return Step::done();
            }
            if !browser.waiting.contains(key)
                && browser
                    .loads
                    .get(key)
                    .is_some_and(|s| !matches!(s, ChildState::Error { .. }))
            {
                return Step::done();
            }
            match browser.session_for(source, node.database()) {
                Ok(session_id) => {
                    browser.waiting.remove(key);
                    browser.tokens.insert(key.to_owned(), token);
                    browser
                        .loads
                        .insert(key.to_owned(), ChildState::loading("Loading…"));
                    (node, browser.generation, token, session_id)
                }
                Err(database) => {
                    browser.waiting.insert(key.to_owned());
                    browser
                        .loads
                        .insert(key.to_owned(), ChildState::loading("Connecting…"));
                    drop(inner);
                    self.changed(connection_id);
                    return Step::NeedsSession { database };
                }
            }
        };
        self.changed(connection_id);
        let include_system = self.include_system(source, connection_id);
        let fetched = Self::fetch_children(source, &node, &session_id, include_system).await;
        let step = {
            let mut inner = self.lock();
            let Some(browser) = inner.browsers.get_mut(connection_id).filter(|b| {
                b.generation == generation && b.tokens.get(key).copied() == Some(token)
            }) else {
                return Step::done();
            };
            match fetched {
                Ok(nodes) => {
                    browser
                        .loads
                        .insert(key.to_owned(), ChildState::Loaded { nodes });
                    Step::done()
                }
                Err(error) => Self::fail(browser, Some(key), &error, &session_id),
            }
        };
        self.changed(connection_id);
        step
    }

    async fn fetch_children(
        source: &dyn CatalogSource,
        node: &ObjNode,
        session_id: &str,
        include_system: bool,
    ) -> CmdResult<Vec<ObjNode>> {
        match node {
            ObjNode::Database {
                key,
                connection_id,
                name,
                ..
            } => {
                let engine = source.session_info(session_id)?.engine;
                let container = Container {
                    database: Some(name.clone()),
                    schema: None,
                    parent: None,
                };
                let (kinds, schemas) = tokio::try_join!(
                    source.kinds(session_id, &container, include_system),
                    async {
                        if engine == Engine::Postgres {
                            source.schemas(session_id, name).await
                        } else {
                            Ok(Vec::new())
                        }
                    },
                )?;
                Ok(database_children(
                    key,
                    connection_id,
                    name,
                    engine,
                    &kinds,
                    &schemas,
                    include_system,
                ))
            }
            ObjNode::Schema {
                key,
                connection_id,
                database,
                name,
                ..
            } => {
                let container = Container {
                    database: Some(database.clone()),
                    schema: Some(name.clone()),
                    parent: None,
                };
                let kinds = source.kinds(session_id, &container, include_system).await?;
                Ok(schema_children(key, connection_id, database, name, &kinds))
            }
            ObjNode::Group {
                key,
                connection_id,
                container,
                kind,
                ..
            } => {
                let objects = source
                    .list(session_id, container, *kind, include_system)
                    .await?;
                Ok(group_children(key, connection_id, &objects))
            }
            ObjNode::Object {
                key,
                connection_id,
                summary,
                ..
            } => {
                let object = &summary.object;
                let container = Container {
                    database: object.database.clone(),
                    schema: object.schema.clone(),
                    parent: Some(object.clone()),
                };
                let kinds = source.kinds(session_id, &container, include_system).await?;
                Ok(object_children(key, connection_id, object, &kinds))
            }
            ObjNode::Section { children, .. } => Ok(children.clone()),
            ObjNode::Panel { .. } | ObjNode::RedisDb { .. } | ObjNode::Action { .. } => {
                Ok(Vec::new())
            }
        }
    }

    /// The interface could not open the session a load needed (the user
    /// cancelled the password prompt): the root goes back to idle, a node
    /// says it is not connected.
    pub fn session_cancelled(&self, connection_id: &str, key: Option<&str>) {
        {
            let mut inner = self.lock();
            let Some(browser) = inner.browsers.get_mut(connection_id) else {
                return;
            };
            Self::cancel_wait(browser, key);
        }
        self.changed(connection_id);
    }

    fn cancel_wait(browser: &mut Browser, key: Option<&str>) {
        match key {
            None => {
                browser.root_waits = false;
                browser.root = ChildState::Idle;
            }
            Some(key) => {
                browser.waiting.remove(key);
                browser.loads.insert(
                    key.to_owned(),
                    ChildState::Error {
                        title: "Not connected".to_owned(),
                        message: "The password prompt was cancelled.".to_owned(),
                        reconnect: false,
                    },
                );
            }
        }
    }

    /// Stops browsing a connection: forgets its tree and closes the
    /// sessions it opened on other databases (the connection's own session
    /// belongs to the interface). Loads still on their way are dropped.
    pub async fn disconnect(&self, source: &dyn CatalogSource, connection_id: &str) {
        let sessions: Vec<String> = {
            let mut inner = self.lock();
            inner.generations += 1;
            match inner.browsers.remove(connection_id) {
                Some(browser) => browser.databases.into_values().collect(),
                None => Vec::new(),
            }
        };
        self.changed(connection_id);
        for session in sessions {
            source.close_session(&session).await;
        }
    }

    /// A session of the connection is gone (closed, or lost on a call the
    /// browser did not make): the tree stays, the next load that needs it
    /// asks for a new one.
    pub fn session_gone(&self, connection_id: &str, session_id: &str) {
        if let Some(browser) = self.lock().browsers.get_mut(connection_id) {
            browser.drop_session(session_id);
        }
    }

    /// Reloads a node's children, and below it whatever stays expanded
    /// (the interface asks for those again). Without a node (or for a
    /// section), reloads the whole tree of the connection.
    pub async fn refresh(
        &self,
        source: &dyn CatalogSource,
        connection_id: &str,
        key: Option<&str>,
    ) -> Step {
        if !self.lock().browsers.contains_key(connection_id) {
            return self.browse(source, connection_id, None).await;
        }
        let node = {
            let mut inner = self.lock();
            let Some(browser) = inner.browsers.get_mut(connection_id) else {
                return Step::done();
            };
            let node = key.and_then(|k| browser.node(k));
            match &node {
                Some(node) if !matches!(node, ObjNode::Section { .. }) => {
                    browser.forget_below(node.key(), true);
                }
                _ => {
                    browser.forget_below(&object_root_key(connection_id), false);
                    if matches!(browser.root, ChildState::Loading { .. }) {
                        return Step::done();
                    }
                }
            }
            node
        };
        match node {
            Some(node) if !matches!(node, ObjNode::Section { .. }) => {
                self.expand(source, connection_id, node.key()).await
            }
            _ => self.load_root(source, connection_id).await,
        }
    }

    /// Retries a failed load: the tree for `key` `None`, otherwise the
    /// node's children. A failure that needs a new session answers
    /// [`Step::Reconnect`].
    pub async fn retry(
        &self,
        source: &dyn CatalogSource,
        connection_id: &str,
        key: Option<&str>,
    ) -> Step {
        let needs_reconnect = |state: Option<&ChildState>| {
            matches!(
                state,
                Some(ChildState::Error {
                    reconnect: true,
                    ..
                })
            )
        };
        let reconnect = {
            let inner = self.lock();
            inner.browsers.get(connection_id).is_some_and(|b| {
                needs_reconnect(Some(&b.root))
                    || key.is_some_and(|key| needs_reconnect(b.loads.get(key)))
            })
        };
        if reconnect {
            return Step::Reconnect;
        }
        match key {
            None => {
                let loading = self
                    .lock()
                    .browsers
                    .get(connection_id)
                    .is_some_and(|b| matches!(b.root, ChildState::Loading { .. }));
                if loading {
                    return Step::done();
                }
                if self.lock().browsers.contains_key(connection_id) {
                    self.load_root(source, connection_id).await
                } else {
                    self.browse(source, connection_id, None).await
                }
            }
            Some(key) => {
                if let Some(browser) = self.lock().browsers.get_mut(connection_id) {
                    browser.forget_below(key, true);
                }
                self.expand(source, connection_id, key).await
            }
        }
    }

    /// Shows or hides system objects of a connection (for this app run)
    /// and reloads its tree.
    pub async fn set_include_system(
        &self,
        source: &dyn CatalogSource,
        connection_id: &str,
        include: bool,
    ) -> Step {
        {
            let mut inner = self.lock();
            let Some(browser) = inner.browsers.get_mut(connection_id) else {
                return Step::done();
            };
            browser.include_system = Some(include);
        }
        self.refresh(source, connection_id, None).await
    }

    /// The system object choice to keep across a reconnect.
    pub fn include_system_choice(&self, connection_id: &str) -> Option<bool> {
        self.lock()
            .browsers
            .get(connection_id)
            .and_then(|b| b.include_system)
    }

    /// The connections that are browsed now.
    pub fn connections(&self) -> Vec<String> {
        self.lock().browsers.keys().cloned().collect()
    }
}
