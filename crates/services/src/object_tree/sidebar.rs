//! The whole sidebar tree as an interface draws it: folders, connections
//! and saved queries, and under each expanded connection its objects (or a
//! status row while they load, fail or are not browsed yet).
//!
//! Moved out of the Vue UI (`packages/ui/src/lib/tree.ts` `sidebarRows`,
//! and `packages/ui/src/components/tree/collapse.ts`). The Vue UI drew a
//! flat list of rows; a native outline nests them, so each item carries
//! its children when it is expanded.

use std::collections::HashSet;

use serde::Serialize;
use varve_records::{ConnectionProfile, Folder, SavedQuery};

use super::browser::{ChildState, ObjectBrowser};
use super::menu::{NodeMenu, node_menu};
use super::nodes::{ObjNode, object_root_key};
use crate::workspace_tree::TreeNode;

/// The state a status row shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum StatusState {
    /// Not browsed yet: the row offers to connect.
    Idle,
    /// Loading.
    Loading {
        /// `Connecting…` or `Loading…`.
        message: String,
    },
    /// The load failed: the row offers to retry or reconnect.
    Error {
        /// A few words.
        title: String,
        /// What happened.
        message: String,
        /// The fix is a new session.
        reconnect: bool,
    },
    /// Loaded, and there is nothing.
    Empty,
}

/// What a sidebar item is.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Item {
    /// A folder.
    Folder {
        /// The folder.
        folder: Box<Folder>,
        /// Connections in it and its subfolders.
        connections: usize,
    },
    /// A connection profile.
    Connection {
        /// The profile.
        connection: Box<ConnectionProfile>,
        /// `host:port`.
        address: String,
    },
    /// A saved query.
    Query {
        /// The query.
        query: Box<SavedQuery>,
        /// True for the copy under its connection.
        attached: bool,
    },
    /// A node of a connection's object tree.
    Object {
        /// The node.
        node: Box<ObjNode>,
        /// Its menu and actions.
        menu: NodeMenu,
    },
    /// Stands for the children of `owner_key` while they are not there.
    #[serde(rename_all = "camelCase")]
    Status {
        /// The node whose children this is (a connection's tree: its
        /// object root key).
        owner_key: String,
        /// The connection.
        connection_id: String,
        /// What to show.
        state: StatusState,
        /// Nobody asked for these children yet: the interface loads them
        /// (the node is expanded, from this run or the last).
        needs_load: bool,
    },
}

/// One item of the sidebar tree.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidebarItem {
    /// Unique across the sidebar.
    pub key: String,
    /// What it is.
    pub item: Item,
    /// It has (or may have) children.
    pub expandable: bool,
    /// It is shown expanded.
    pub expanded: bool,
    /// Its children when expanded, else empty.
    pub children: Vec<SidebarItem>,
}

/// What the sidebar is drawn from.
#[derive(Debug, Clone, Copy)]
pub struct SidebarState<'a> {
    /// Expanded folders and connections.
    pub expanded: &'a HashSet<String>,
    /// Expanded object nodes.
    pub object_expanded: &'a HashSet<String>,
    /// The filter text.
    pub filter: &'a str,
}

/// An item before its children are walked.
#[derive(Debug, Clone)]
enum Entry<'a> {
    Node(&'a TreeNode),
    Object(Box<ObjNode>),
    Status {
        owner_key: String,
        connection_id: String,
        state: StatusState,
        needs_load: bool,
    },
}

impl Entry<'_> {
    fn key(&self) -> String {
        match self {
            Entry::Node(node) => node.key().to_owned(),
            Entry::Object(node) => node.key().to_owned(),
            Entry::Status { owner_key, .. } => format!("{owner_key}#status"),
        }
    }

    fn name(&self) -> Option<&str> {
        match self {
            Entry::Node(node) => Some(node.name()),
            Entry::Object(node) => Some(node.name()),
            Entry::Status { .. } => None,
        }
    }

    fn item(&self) -> Item {
        match self {
            Entry::Node(TreeNode::Folder { folder, .. }) => Item::Folder {
                folder: folder.clone(),
                connections: connection_count(self),
            },
            Entry::Node(TreeNode::Connection {
                connection,
                address,
                ..
            }) => Item::Connection {
                connection: connection.clone(),
                address: address.clone(),
            },
            Entry::Node(TreeNode::Query {
                query, attached, ..
            }) => Item::Query {
                query: query.clone(),
                attached: *attached,
            },
            Entry::Object(node) => Item::Object {
                menu: node_menu(node),
                node: node.clone(),
            },
            Entry::Status {
                owner_key,
                connection_id,
                state,
                needs_load,
            } => Item::Status {
                owner_key: owner_key.clone(),
                connection_id: connection_id.clone(),
                state: state.clone(),
                needs_load: *needs_load,
            },
        }
    }
}

/// The connections in a folder and its subfolders.
fn connection_count(entry: &Entry<'_>) -> usize {
    fn count(node: &TreeNode) -> usize {
        match node {
            TreeNode::Folder { children, .. } => children.iter().map(count).sum(),
            TreeNode::Connection { .. } => 1,
            TreeNode::Query { .. } => 0,
        }
    }
    match entry {
        Entry::Node(node @ TreeNode::Folder { .. }) => count(node),
        _ => 0,
    }
}

struct Walker<'a> {
    browser: &'a ObjectBrowser,
    state: SidebarState<'a>,
}

impl<'a> Walker<'a> {
    fn status_entries(
        owner_key: &str,
        connection_id: &str,
        state: Option<ChildState>,
    ) -> Vec<Entry<'a>> {
        let status = |state, needs_load| {
            vec![Entry::Status {
                owner_key: owner_key.to_owned(),
                connection_id: connection_id.to_owned(),
                state,
                needs_load,
            }]
        };
        match state {
            None => status(
                StatusState::Loading {
                    message: "Loading…".to_owned(),
                },
                true,
            ),
            Some(ChildState::Idle) => status(StatusState::Idle, false),
            Some(ChildState::Loading { message }) => {
                status(StatusState::Loading { message }, false)
            }
            Some(ChildState::Error {
                title,
                message,
                reconnect,
            }) => status(
                StatusState::Error {
                    title,
                    message,
                    reconnect,
                },
                false,
            ),
            Some(ChildState::Loaded { nodes }) if nodes.is_empty() => {
                status(StatusState::Empty, false)
            }
            Some(ChildState::Loaded { nodes }) => nodes
                .into_iter()
                .map(|node| Entry::Object(Box::new(node)))
                .collect(),
        }
    }

    /// The children of an entry, or `None` for a leaf.
    fn children(&self, entry: &Entry<'a>) -> Option<Vec<Entry<'a>>> {
        match entry {
            Entry::Status { .. } => None,
            Entry::Node(TreeNode::Query { .. }) => None,
            Entry::Node(TreeNode::Folder { children, .. }) => {
                Some(children.iter().map(Entry::Node).collect())
            }
            Entry::Node(TreeNode::Connection {
                connection,
                children,
                ..
            }) => {
                let id = &connection.id;
                let mut out =
                    Self::status_entries(&object_root_key(id), id, Some(self.browser.root(id)));
                out.extend(children.iter().map(Entry::Node));
                Some(out)
            }
            Entry::Object(node) => {
                if !node.expandable() {
                    return None;
                }
                if let ObjNode::Section { children, .. } = node.as_ref() {
                    return Some(
                        children
                            .iter()
                            .map(|child| Entry::Object(Box::new(child.clone())))
                            .collect(),
                    );
                }
                Some(Self::status_entries(
                    node.key(),
                    node.connection_id(),
                    self.browser.children(node.connection_id(), node.key()),
                ))
            }
        }
    }

    fn is_expanded(&self, entry: &Entry<'_>, filtered: bool) -> bool {
        match entry {
            Entry::Node(node) => filtered || self.state.expanded.contains(node.key()),
            Entry::Object(node) => self.state.object_expanded.contains(node.key()),
            Entry::Status { .. } => false,
        }
    }

    fn walk_all(&self, list: Vec<Entry<'a>>, filtered: bool) -> Vec<SidebarItem> {
        list.into_iter()
            .map(|entry| {
                let children = self.children(&entry);
                let expandable = children.is_some();
                let expanded = expandable && self.is_expanded(&entry, filtered);
                let children = match children {
                    Some(children) if expanded => self.walk_all(children, filtered),
                    _ => Vec::new(),
                };
                SidebarItem {
                    key: entry.key(),
                    item: entry.item(),
                    expandable,
                    expanded,
                    children,
                }
            })
            .collect()
    }

    /// Entries that match, with their whole subtree, and entries with
    /// matching descendants among what is loaded, with only those.
    fn keep(&self, list: Vec<Entry<'a>>, needle: &str) -> Vec<SidebarItem> {
        let mut out = Vec::new();
        for entry in list {
            let Some(name) = entry.name() else { continue };
            if name.to_lowercase().contains(needle) {
                let children = self.children(&entry);
                let expandable = children.is_some();
                let expanded = expandable && self.is_expanded(&entry, true);
                let children = match children {
                    Some(children) if expanded => self.walk_all(children, true),
                    _ => Vec::new(),
                };
                out.push(SidebarItem {
                    key: entry.key(),
                    item: entry.item(),
                    expandable,
                    expanded,
                    children,
                });
                continue;
            }
            let loaded: Vec<Entry<'a>> = self
                .children(&entry)
                .unwrap_or_default()
                .into_iter()
                .filter(|c| !matches!(c, Entry::Status { .. }))
                .collect();
            let kept = self.keep(loaded, needle);
            if !kept.is_empty() {
                out.push(SidebarItem {
                    key: entry.key(),
                    item: entry.item(),
                    expandable: true,
                    expanded: true,
                    children: kept,
                });
            }
        }
        out
    }
}

/// The sidebar tree. With a filter, an item whose name matches is kept
/// with its whole subtree (folders and connections in it expanded,
/// objects as the user left them), and an item with matching descendants
/// among what is loaded is kept, expanded, with only those. The filter
/// never loads anything.
#[must_use]
pub fn sidebar_items(
    roots: &[TreeNode],
    state: SidebarState<'_>,
    browser: &ObjectBrowser,
) -> Vec<SidebarItem> {
    let walker = Walker { browser, state };
    let top: Vec<Entry<'_>> = roots.iter().map(Entry::Node).collect();
    let needle = state.filter.trim().to_lowercase();
    if needle.is_empty() {
        walker.walk_all(top, false)
    } else {
        walker.keep(top, &needle)
    }
}

/// Open keys to close: folders and connections, and object nodes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollapsePlan {
    /// Folders and connections.
    pub workspace: Vec<String>,
    /// Object nodes.
    pub objects: Vec<String>,
}

fn find<'a>(nodes: &'a [TreeNode], key: &str) -> Option<&'a TreeNode> {
    nodes.iter().find_map(|node| {
        if node.key() == key {
            Some(node)
        } else {
            find(node.children(), key)
        }
    })
}

/// What collapsing the item `key` closes: the item and every open item
/// under it, also those not on screen (under a closed folder), so opening
/// it again shows only its direct children. A folder or connection takes
/// the folders, connections and object trees inside it along; an object
/// node the object nodes below it.
#[must_use]
pub fn collapse_plan(
    roots: &[TreeNode],
    key: &str,
    expanded: &HashSet<String>,
    object_expanded: &HashSet<String>,
) -> CollapsePlan {
    let sorted = |keys: Vec<String>| {
        let mut keys = keys;
        keys.sort();
        keys
    };
    let Some(node) = find(roots, key) else {
        let prefix = format!("{key}/");
        let objects = object_expanded
            .iter()
            .filter(|k| k.as_str() == key || k.starts_with(&prefix))
            .cloned()
            .collect();
        return CollapsePlan {
            workspace: Vec::new(),
            objects: sorted(objects),
        };
    };
    let mut workspace = Vec::new();
    let mut prefixes = Vec::new();
    fn walk(
        node: &TreeNode,
        expanded: &HashSet<String>,
        workspace: &mut Vec<String>,
        prefixes: &mut Vec<String>,
    ) {
        if matches!(node, TreeNode::Query { .. }) {
            return;
        }
        if expanded.contains(node.key()) {
            workspace.push(node.key().to_owned());
        }
        if let TreeNode::Connection { connection, .. } = node {
            prefixes.push(format!("{}/", object_root_key(&connection.id)));
        }
        for child in node.children() {
            walk(child, expanded, workspace, prefixes);
        }
    }
    walk(node, expanded, &mut workspace, &mut prefixes);
    let objects = object_expanded
        .iter()
        .filter(|k| prefixes.iter().any(|p| k.starts_with(p)))
        .cloned()
        .collect();
    CollapsePlan {
        workspace,
        objects: sorted(objects),
    }
}
