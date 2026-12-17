//! The context menu and the default action of object tree nodes.
//!
//! Moved out of the Vue UI (`packages/ui/src/components/tree/objectActions.ts`
//! `objectMenuItems`, `defaultAction`, `doubleClickExpands`). The native
//! interfaces get an entry once they have the screen it opens: this lists
//! the entries of the object browser and the overview (open overview,
//! refresh, copy names). New query and select rows need query editors on a
//! chosen database, which come with the editor tabs; properties, DDL, data,
//! explain, the designers and editors, New and Drop come with the phases
//! that port those screens, with the editor rules of
//! `packages/ui/src/lib/editorKinds.ts`.

use serde::{Deserialize, Serialize};
use varve_core::Engine;

use super::nodes::{DATA_KINDS, ObjNode, display_name, qualified_name};

/// The id of a menu entry or default action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObjectAction {
    /// Open the overview of a database or schema.
    Overview,
    /// Open a node's details or tool (not offered yet).
    Open,
    /// View a table's data (not offered yet).
    Data,
    /// Load the node's children again.
    Refresh,
    /// Copy the object's name.
    CopyName,
    /// Copy the schema or database qualified, quoted name.
    CopyQualified,
    /// Open the key browser on a Redis database (not offered yet).
    BrowseKeys,
}

/// One entry of a context menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuItem {
    /// What it does.
    pub id: ObjectAction,
    /// The label, in sentence case.
    pub label: &'static str,
    /// A separator goes before it.
    pub separator_before: bool,
}

impl MenuItem {
    fn new(id: ObjectAction, label: &'static str) -> Self {
        Self {
            id,
            label,
            separator_before: false,
        }
    }

    fn after_separator(mut self) -> Self {
        self.separator_before = true;
        self
    }
}

/// What a row of an object node does: its context menu, what Return or a
/// double click runs, and whether a double click opens the row instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeMenu {
    /// The context menu.
    pub items: Vec<MenuItem>,
    /// What Return or a double click runs; `None` for nodes that open.
    pub default_action: Option<ObjectAction>,
    /// A double click opens the row (see [`double_click_expands`]).
    pub double_click_expands: bool,
}

/// The menu and actions of a node.
#[must_use]
pub fn node_menu(node: &ObjNode) -> NodeMenu {
    NodeMenu {
        items: object_menu(node),
        default_action: default_action(node),
        double_click_expands: double_click_expands(node.expandable(), Some(node)),
    }
}

/// The context menu of an object tree node.
#[must_use]
pub fn object_menu(node: &ObjNode) -> Vec<MenuItem> {
    match node {
        ObjNode::Database { .. } | ObjNode::Schema { .. } => vec![
            MenuItem::new(ObjectAction::Overview, "Open overview"),
            MenuItem::new(ObjectAction::Refresh, "Refresh"),
            MenuItem::new(ObjectAction::CopyName, "Copy name").after_separator(),
        ],
        ObjNode::Group { .. } => vec![MenuItem::new(ObjectAction::Refresh, "Refresh")],
        ObjNode::Object { summary, .. } => {
            let object = &summary.object;
            let mut items = vec![MenuItem::new(ObjectAction::CopyName, "Copy name")];
            if object.schema.is_some() || object.database.is_some() {
                items.push(MenuItem::new(
                    ObjectAction::CopyQualified,
                    "Copy qualified name",
                ));
            }
            if summary.has_children {
                items.push(MenuItem::new(ObjectAction::Refresh, "Refresh"));
            }
            items
        }
        ObjNode::Section { .. }
        | ObjNode::Panel { .. }
        | ObjNode::RedisDb { .. }
        | ObjNode::Action { .. } => Vec::new(),
    }
}

/// The text a copy entry puts on the clipboard: the object's name, or its
/// quoted, schema or database qualified name. `None` for other entries and
/// for a qualified name of a node that is not an object of a schema or
/// database.
#[must_use]
pub fn copy_text(engine: Engine, node: &ObjNode, action: ObjectAction) -> Option<String> {
    let object = node.object();
    match action {
        ObjectAction::CopyName => Some(object.map_or_else(
            || node.name().to_owned(),
            |object| display_name(object, false),
        )),
        ObjectAction::CopyQualified => object
            .filter(|o| o.schema.is_some() || o.database.is_some())
            .map(|object| qualified_name(engine, object)),
        _ => None,
    }
}

/// What Return or a double click does: databases and schemas open their
/// overview, objects their data or details, tools open; groups and the
/// server section (`None`) expand instead.
#[must_use]
pub fn default_action(node: &ObjNode) -> Option<ObjectAction> {
    match node {
        ObjNode::Database { .. } | ObjNode::Schema { .. } => Some(ObjectAction::Overview),
        ObjNode::Object { summary, .. } => Some(if DATA_KINDS.contains(&summary.object.kind) {
            ObjectAction::Data
        } else {
            ObjectAction::Open
        }),
        ObjNode::Panel { .. } | ObjNode::Action { .. } => Some(ObjectAction::Open),
        ObjNode::RedisDb { .. } => Some(ObjectAction::BrowseKeys),
        ObjNode::Group { .. } | ObjNode::Section { .. } => None,
    }
}

/// Whether a double click on a row opens it (shows what is under it)
/// instead of running its action: every row that can open does, except a
/// real object such as a table, whose double click opens its data or its
/// editor while its columns stay behind the disclosure triangle. `node` is
/// `None` for folders and connections.
#[must_use]
pub fn double_click_expands(expandable: bool, node: Option<&ObjNode>) -> bool {
    expandable && !matches!(node, Some(ObjNode::Object { .. }))
}
