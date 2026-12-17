//! The sidebar's workspace tree, built from the flat records.
//!
//! Moved out of the Vue UI (`packages/ui/src/lib/tree.ts`, `buildTree` and
//! `filterTree`) so every interface shows the same tree. Folders come first,
//! then connections, then saved queries, each by manual order. Records whose
//! folder is missing, and folders whose parent chain loops, go to the top
//! level so nothing is ever hidden. Saved queries attached to a connection
//! also appear under that connection (design doc 3.4).

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use serde::Serialize;
use varve_records::{ConnectionProfile, Folder, SavedQuery};

use crate::commands::Tree;
use crate::display::host_port;

/// One node of the workspace tree.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TreeNode {
    /// A folder with its children.
    #[serde(rename_all = "camelCase")]
    Folder {
        /// Unique among all nodes: `folder:<id>`.
        key: String,
        /// The folder.
        folder: Box<Folder>,
        /// Subfolders, connections and saved queries in it.
        children: Vec<TreeNode>,
    },
    /// A connection profile with the saved queries attached to it.
    #[serde(rename_all = "camelCase")]
    Connection {
        /// Unique among all nodes: `connection:<id>`.
        key: String,
        /// The connection profile.
        connection: Box<ConnectionProfile>,
        /// `host:port` as the sidebar shows it ([`host_port`]).
        address: String,
        /// The attached saved queries (`attached` is true on each).
        children: Vec<TreeNode>,
    },
    /// A saved query.
    #[serde(rename_all = "camelCase")]
    Query {
        /// Unique among all nodes: `query:<id>`, or
        /// `attached:<connection id>:<id>` for the copy under its connection.
        key: String,
        /// The saved query.
        query: Box<SavedQuery>,
        /// True for the copy shown under its connection.
        attached: bool,
    },
}

impl TreeNode {
    /// The node's unique key.
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::Folder { key, .. } | Self::Connection { key, .. } | Self::Query { key, .. } => {
                key
            }
        }
    }

    /// The name shown for the node.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Folder { folder, .. } => &folder.name,
            Self::Connection { connection, .. } => &connection.name,
            Self::Query { query, .. } => &query.name,
        }
    }

    /// The node's children (none for a saved query).
    #[must_use]
    pub fn children(&self) -> &[TreeNode] {
        match self {
            Self::Folder { children, .. } | Self::Connection { children, .. } => children,
            Self::Query { .. } => &[],
        }
    }

    fn with_children(&self, kept: Vec<TreeNode>) -> TreeNode {
        match self {
            Self::Folder { key, folder, .. } => Self::Folder {
                key: key.clone(),
                folder: folder.clone(),
                children: kept,
            },
            Self::Connection {
                key,
                connection,
                address,
                ..
            } => Self::Connection {
                key: key.clone(),
                connection: connection.clone(),
                address: address.clone(),
                children: kept,
            },
            Self::Query { .. } => self.clone(),
        }
    }
}

/// Manual order first, then the name. The Vue UI broke ties with
/// `localeCompare`; this compares case-insensitively and then exactly, which
/// gives the same order for every name that differs in more than accents.
fn by_sort_order(a_order: i64, a_name: &str, b_order: i64, b_name: &str) -> Ordering {
    a_order
        .cmp(&b_order)
        .then_with(|| a_name.to_lowercase().cmp(&b_name.to_lowercase()))
        .then_with(|| a_name.cmp(b_name))
}

/// Builds the tree from the flat records of [`Tree`].
#[must_use]
pub fn build_tree(records: &Tree) -> Vec<TreeNode> {
    let folder_ids: HashSet<&str> = records.folders.iter().map(|f| f.id.as_str()).collect();
    let parent_of: HashMap<&str, Option<&str>> = records
        .folders
        .iter()
        .map(|f| (f.id.as_str(), f.parent_id.as_deref()))
        .collect();

    // A folder whose ancestors loop back to itself is shown at the top level.
    let loops = |id: &str| -> bool {
        let mut seen: HashSet<&str> = HashSet::from([id]);
        let mut cursor = parent_of.get(id).copied().flatten();
        while let Some(current) = cursor {
            if !seen.insert(current) {
                return true;
            }
            cursor = parent_of.get(current).copied().flatten();
        }
        false
    };
    let home = |folder_id: Option<&str>| -> Option<String> {
        folder_id
            .filter(|id| folder_ids.contains(id))
            .map(str::to_string)
    };

    let mut folders: Vec<&Folder> = records.folders.iter().collect();
    folders.sort_by(|a, b| by_sort_order(a.sort_order, &a.name, b.sort_order, &b.name));
    let mut connections: Vec<&ConnectionProfile> = records.connections.iter().collect();
    connections.sort_by(|a, b| by_sort_order(a.sort_order, &a.name, b.sort_order, &b.name));
    let mut queries: Vec<&SavedQuery> = records.queries.iter().collect();
    queries.sort_by(|a, b| by_sort_order(a.sort_order, &a.name, b.sort_order, &b.name));

    let mut attached: HashMap<&str, Vec<&SavedQuery>> = HashMap::new();
    for query in &queries {
        if let Some(connection_id) = query.connection_id.as_deref() {
            attached.entry(connection_id).or_default().push(query);
        }
    }

    let mut children: HashMap<Option<String>, Vec<TreeNode>> = HashMap::new();
    for folder in &folders {
        let parent = if loops(&folder.id) {
            None
        } else {
            home(folder.parent_id.as_deref())
        };
        children.entry(parent).or_default().push(TreeNode::Folder {
            key: format!("folder:{}", folder.id),
            folder: Box::new((*folder).clone()),
            children: Vec::new(),
        });
    }
    for connection in &connections {
        let parent = home(connection.folder_id.as_deref());
        let queries = attached
            .get(connection.id.as_str())
            .map(|list| {
                list.iter()
                    .map(|query| TreeNode::Query {
                        key: format!("attached:{}:{}", connection.id, query.id),
                        query: Box::new((*query).clone()),
                        attached: true,
                    })
                    .collect()
            })
            .unwrap_or_default();
        children
            .entry(parent)
            .or_default()
            .push(TreeNode::Connection {
                key: format!("connection:{}", connection.id),
                connection: Box::new((*connection).clone()),
                address: host_port(&connection.host, connection.port),
                children: queries,
            });
    }
    for query in &queries {
        let parent = home(query.folder_id.as_deref());
        children.entry(parent).or_default().push(TreeNode::Query {
            key: format!("query:{}", query.id),
            query: Box::new((*query).clone()),
            attached: false,
        });
    }

    fn attach(
        nodes: Vec<TreeNode>,
        children: &mut HashMap<Option<String>, Vec<TreeNode>>,
    ) -> Vec<TreeNode> {
        nodes
            .into_iter()
            .map(|node| match node {
                TreeNode::Folder { key, folder, .. } => {
                    let own = children
                        .remove(&Some(folder.id.clone()))
                        .unwrap_or_default();
                    TreeNode::Folder {
                        key,
                        children: attach(own, children),
                        folder,
                    }
                }
                other => other,
            })
            .collect()
    }
    let top = children.remove(&None).unwrap_or_default();
    attach(top, &mut children)
}

/// Keeps nodes whose name contains `text` (case-insensitive) with their whole
/// subtree, and the ancestors of matches. An empty filter keeps everything.
#[must_use]
pub fn filter_tree(nodes: &[TreeNode], text: &str) -> Vec<TreeNode> {
    let needle = text.trim().to_lowercase();
    if needle.is_empty() {
        return nodes.to_vec();
    }
    filter_with(nodes, &needle)
}

fn filter_with(nodes: &[TreeNode], needle: &str) -> Vec<TreeNode> {
    let mut out = Vec::new();
    for node in nodes {
        if node.name().to_lowercase().contains(needle) {
            out.push(node.clone());
            continue;
        }
        let kept = filter_with(node.children(), needle);
        if !kept.is_empty() {
            out.push(node.with_children(kept));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use varve_core::Engine;
    use varve_records::{ConnectionOptions, Environment, SshSettings, TlsSettings};

    fn folder(id: &str, parent_id: Option<&str>, sort_order: i64, name: &str) -> Folder {
        Folder {
            id: id.into(),
            workspace_id: "personal".into(),
            parent_id: parent_id.map(Into::into),
            name: name.into(),
            color: None,
            sort_order,
            created_at: 0,
            updated_at: 0,
            version: 1,
        }
    }

    fn connection(id: &str, folder_id: Option<&str>, sort_order: i64) -> ConnectionProfile {
        ConnectionProfile {
            id: id.into(),
            workspace_id: "personal".into(),
            folder_id: folder_id.map(Into::into),
            name: id.into(),
            color: None,
            sort_order,
            engine: Engine::Postgres,
            host: "localhost".into(),
            port: 5432,
            database: None,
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

    fn query(id: &str, folder_id: Option<&str>, connection_id: Option<&str>) -> SavedQuery {
        SavedQuery {
            id: id.into(),
            workspace_id: "personal".into(),
            folder_id: folder_id.map(Into::into),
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

    fn keys(nodes: &[TreeNode]) -> Vec<&str> {
        nodes.iter().map(TreeNode::key).collect()
    }

    #[test]
    fn nests_folders_and_orders_folders_connections_and_queries_by_sort_order() {
        let tree = build_tree(&Tree {
            folders: vec![
                folder("webshop", None, 1, "webshop"),
                folder("billing", None, 0, "billing"),
                folder("archive", Some("webshop"), 0, "archive"),
            ],
            connections: vec![
                connection("orders", Some("webshop"), 2),
                connection("staging", Some("webshop"), 1),
                connection("local", None, 0),
            ],
            queries: vec![
                query("revenue", Some("webshop"), None),
                query("scratch", None, None),
            ],
        });
        assert_eq!(
            keys(&tree),
            [
                "folder:billing",
                "folder:webshop",
                "connection:local",
                "query:scratch"
            ]
        );
        assert_eq!(
            keys(tree[1].children()),
            [
                "folder:archive",
                "connection:staging",
                "connection:orders",
                "query:revenue"
            ]
        );
    }

    #[test]
    fn puts_records_with_a_missing_folder_and_looping_folders_at_the_top_level() {
        let tree = build_tree(&Tree {
            folders: vec![
                folder("a", Some("b"), 0, "a"),
                folder("b", Some("a"), 0, "b"),
            ],
            connections: vec![connection("lost", Some("deleted-folder"), 0)],
            queries: Vec::new(),
        });
        let mut found = keys(&tree);
        found.sort_unstable();
        assert_eq!(found, ["connection:lost", "folder:a", "folder:b"]);
    }

    #[test]
    fn shows_attached_queries_under_their_connection_as_well() {
        let tree = build_tree(&Tree {
            folders: Vec::new(),
            connections: vec![connection("orders", None, 0)],
            queries: vec![query("q1", None, Some("orders"))],
        });
        assert_eq!(keys(&tree), ["connection:orders", "query:q1"]);
        assert_eq!(keys(tree[0].children()), ["attached:orders:q1"]);
    }

    #[test]
    fn filter_keeps_matches_with_their_ancestors() {
        let tree = build_tree(&Tree {
            folders: vec![
                folder("webshop", None, 0, "Webshop"),
                folder("legacy", None, 1, "Legacy"),
            ],
            connections: vec![
                connection("Orders primary", Some("webshop"), 0),
                connection("CMS", Some("legacy"), 0),
            ],
            queries: Vec::new(),
        });
        let filtered = filter_tree(&tree, "orders");
        assert_eq!(keys(&filtered), ["folder:webshop"]);
        assert_eq!(keys(filtered[0].children()), ["connection:Orders primary"]);
        assert_eq!(filter_tree(&tree, "  ").len(), 2);
    }

    #[test]
    fn a_folder_match_keeps_its_whole_subtree() {
        let tree = build_tree(&Tree {
            folders: vec![folder("webshop", None, 0, "Webshop")],
            connections: vec![connection("Orders", Some("webshop"), 0)],
            queries: Vec::new(),
        });
        let filtered = filter_tree(&tree, "WEB");
        assert_eq!(keys(filtered[0].children()), ["connection:Orders"]);
    }

    #[test]
    fn serializes_with_a_kind_tag_and_camel_case_keys() -> Result<(), serde_json::Error> {
        let tree = build_tree(&Tree {
            folders: Vec::new(),
            connections: vec![connection("orders", None, 0)],
            queries: vec![query("q1", None, Some("orders"))],
        });
        let json = serde_json::to_value(&tree)?;
        assert_eq!(json[0]["kind"], "connection");
        assert_eq!(json[0]["children"][0]["kind"], "query");
        assert_eq!(json[0]["children"][0]["attached"], true);
        assert_eq!(json[0]["connection"]["folderId"], serde_json::Value::Null);
        assert_eq!(json[0]["address"], "localhost:5432");
        Ok(())
    }
}
