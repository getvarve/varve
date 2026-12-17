//! Methods of the object browser, the sidebar it draws into, the object
//! menus and the overview.
//!
//! The object trees live in the core (`varve_services::object_tree`): a
//! call answers with a step (`done`, `needsSession`, `reconnect`), and the
//! app draws the sidebar from `sidebar_items`. The core sends
//! `objectsChanged` with the connection id whenever a tree changed (a load
//! started or ended), so the app draws again while loads run.
//!
//! When a step asks for a session, the app opens one with `connect_start`
//! (on the step's database, if it names one), hands it over with
//! `objects_attach` and calls again; a cancelled prompt goes to
//! `objects_session_cancelled`.

// See `api.rs`: the services' `CmdError` is returned as it is.
#![allow(clippy::result_large_err)]

use std::collections::HashSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use varve_core::Engine;
use varve_services::commands::run_blocking;
use varve_services::object_tree::menu::{NodeMenu, ObjectAction, copy_text, node_menu};
use varve_services::object_tree::nodes::ObjNode;
use varve_services::object_tree::overview::{
    OverviewFilter, OverviewView, SortState, overview_container, prepare_overview, row_node,
};
use varve_services::object_tree::sidebar::{SidebarState, collapse_plan, sidebar_items};
use varve_services::workspace_tree::build_tree;

use crate::api::{CallError, Core, Failure, decode_required, encode};

/// The event sent when a connection's object tree changed.
pub const OBJECTS_CHANGED_EVENT: &str = "objectsChanged";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Browse {
    connection_id: String,
    #[serde(default)]
    include_system: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Connection {
    connection_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Attach {
    connection_id: String,
    #[serde(default)]
    database: Option<String>,
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionGone {
    connection_id: String,
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NodeKey {
    connection_id: String,
    key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MaybeNodeKey {
    connection_id: String,
    #[serde(default)]
    key: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IncludeSystem {
    connection_id: String,
    include: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Sidebar {
    #[serde(default)]
    filter: String,
    #[serde(default)]
    expanded: HashSet<String>,
    #[serde(default)]
    object_expanded: HashSet<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Collapse {
    key: String,
    #[serde(default)]
    expanded: HashSet<String>,
    #[serde(default)]
    object_expanded: HashSet<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Copy {
    engine: Engine,
    node: ObjNode,
    action: ObjectAction,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Prepare {
    connection_id: String,
    session_id: String,
    #[serde(default)]
    database: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct List {
    connection_id: String,
    session_id: String,
    #[serde(default)]
    database: Option<String>,
    choice: String,
    #[serde(default)]
    replace: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct View {
    connection_id: String,
    id: u64,
    #[serde(default)]
    sort: Option<SortState>,
    #[serde(default)]
    filter: OverviewFilter,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ById {
    id: u64,
}

/// The overview's rows with the tree node of each, so a row shares the
/// tree's menu.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ViewWithNodes {
    #[serde(flatten)]
    pub(crate) view: OverviewView,
    pub(crate) nodes: Vec<ObjNode>,
    /// The menu and actions of each node.
    pub(crate) menus: Vec<NodeMenu>,
}

/// The browser state the connection menu needs.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ObjectsState {
    browsing: bool,
    include_system: bool,
}

/// Runs `method` when it belongs to this module.
pub async fn dispatch(
    core: &Arc<Core>,
    method: &str,
    request: &str,
) -> Option<Result<Value, CallError>> {
    let source = core.services.as_ref();
    Some(match method {
        "objects_browse" => match decode_required::<Browse>(request) {
            Ok(Browse {
                connection_id,
                include_system,
            }) => encode(
                core.objects
                    .browse(source, &connection_id, include_system)
                    .await,
            ),
            Err(error) => Err(error),
        },
        "objects_attach" => match decode_required::<Attach>(request) {
            Ok(Attach {
                connection_id,
                database,
                session_id,
            }) => {
                core.objects
                    .attach(source, &connection_id, database.as_deref(), &session_id)
                    .await;
                Ok(Value::Null)
            }
            Err(error) => Err(error),
        },
        "objects_expand" => match decode_required::<NodeKey>(request) {
            Ok(NodeKey { connection_id, key }) => {
                encode(core.objects.expand(source, &connection_id, &key).await)
            }
            Err(error) => Err(error),
        },
        "objects_refresh" => match decode_required::<MaybeNodeKey>(request) {
            Ok(MaybeNodeKey { connection_id, key }) => encode(
                core.objects
                    .refresh(source, &connection_id, key.as_deref())
                    .await,
            ),
            Err(error) => Err(error),
        },
        "objects_retry" => match decode_required::<MaybeNodeKey>(request) {
            Ok(MaybeNodeKey { connection_id, key }) => encode(
                core.objects
                    .retry(source, &connection_id, key.as_deref())
                    .await,
            ),
            Err(error) => Err(error),
        },
        "objects_session_cancelled" => match decode_required::<MaybeNodeKey>(request) {
            Ok(MaybeNodeKey { connection_id, key }) => {
                core.objects
                    .session_cancelled(&connection_id, key.as_deref());
                Ok(Value::Null)
            }
            Err(error) => Err(error),
        },
        "objects_disconnect" => match decode_required::<Connection>(request) {
            Ok(Connection { connection_id }) => {
                core.objects.disconnect(source, &connection_id).await;
                Ok(Value::Null)
            }
            Err(error) => Err(error),
        },
        "objects_session_gone" => match decode_required::<SessionGone>(request) {
            Ok(SessionGone {
                connection_id,
                session_id,
            }) => {
                core.objects.session_gone(&connection_id, &session_id);
                Ok(Value::Null)
            }
            Err(error) => Err(error),
        },
        "objects_set_include_system" => match decode_required::<IncludeSystem>(request) {
            Ok(IncludeSystem {
                connection_id,
                include,
            }) => encode(
                core.objects
                    .set_include_system(source, &connection_id, include)
                    .await,
            ),
            Err(error) => Err(error),
        },
        "objects_state" => match decode_required::<Connection>(request) {
            Ok(Connection { connection_id }) => encode(ObjectsState {
                browsing: core.objects.browsing(&connection_id),
                include_system: core.objects.include_system(source, &connection_id),
            }),
            Err(error) => Err(error),
        },
        "sidebar_items" => sidebar(core, request).await,
        "sidebar_collapse_plan" => collapse(core, request).await,
        "object_copy_text" => copy(request),
        "overview_prepare" => prepare(core, request).await,
        "overview_list" => list(core, request).await,
        "overview_view" => view(core, request),
        "overview_forget" => match decode_required::<ById>(request) {
            Ok(ById { id }) => {
                core.overviews.forget(id);
                Ok(Value::Null)
            }
            Err(error) => Err(error),
        },
        _ => return None,
    })
}

async fn sidebar(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let Sidebar {
        filter,
        expanded,
        object_expanded,
    } = decode_required(request)?;
    let services = Arc::clone(&core.services);
    let records = run_blocking(move || services.tree()).await?;
    let roots = build_tree(&records);
    let state = SidebarState {
        expanded: &expanded,
        object_expanded: &object_expanded,
        filter: &filter,
    };
    encode(sidebar_items(&roots, state, &core.objects))
}

async fn collapse(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let Collapse {
        key,
        expanded,
        object_expanded,
    } = decode_required(request)?;
    let services = Arc::clone(&core.services);
    let records = run_blocking(move || services.tree()).await?;
    let roots = build_tree(&records);
    encode(collapse_plan(&roots, &key, &expanded, &object_expanded))
}

fn copy(request: &str) -> Result<Value, CallError> {
    let Copy {
        engine,
        node,
        action,
    } = decode_required(request)?;
    match copy_text(engine, &node, action) {
        Some(text) => encode(text),
        None => Err(Failure::new("badRequest", format!("{action:?} copies nothing here")).into()),
    }
}

async fn prepare(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let Prepare {
        connection_id,
        session_id,
        database,
    } = decode_required(request)?;
    let prepared = prepare_overview(
        core.services.as_ref(),
        &core.objects,
        &connection_id,
        &session_id,
        database.as_deref(),
    )
    .await?;
    encode(prepared)
}

async fn list(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let List {
        connection_id,
        session_id,
        database,
        choice,
        replace,
    } = decode_required(request)?;
    let source = core.services.as_ref();
    let include_system = core.objects.include_system(source, &connection_id);
    let container = overview_container(database.as_deref(), &choice);
    let id = core
        .overviews
        .list(source, &session_id, &container, include_system, replace)
        .await?;
    encode(json!({ "id": id }))
}

fn view(core: &Arc<Core>, request: &str) -> Result<Value, CallError> {
    let View {
        connection_id,
        id,
        sort,
        filter,
    } = decode_required(request)?;
    let view = core.overviews.view(id, sort.unwrap_or_default(), &filter)?;
    let nodes: Vec<ObjNode> = view
        .rows
        .iter()
        .map(|row| row_node(&connection_id, row))
        .collect();
    let menus = nodes.iter().map(node_menu).collect();
    encode(ViewWithNodes { view, nodes, menus })
}
