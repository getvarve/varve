import Foundation

// The object browser, the sidebar it draws into, the object menus and the overview
// (`crates/ffi/src/objects.rs`, `crates/services/src/object_tree`). The trees live in the core:
// the app draws ``SidebarItem``s, answers a ``ObjectStep`` that asks for a session, and draws
// again on ``CoreEvent/objectsChanged``.

public extension CoreEvent {
    /// A connection's object tree changed (a load started or ended); the payload is
    /// ``ObjectsChanged``.
    static let objectsChanged = "objectsChanged"
}

/// The payload of ``CoreEvent/objectsChanged``.
public struct ObjectsChanged: Decodable, Sendable {
    public var connectionId: String
}

/// What the app has to do before an object browser call can go on.
public enum ObjectStep: Decodable, Sendable, Equatable {
    /// The tree is up to date. `lostSessions`: sessions the server no longer knows; the app
    /// forgets them, so the next call opens new ones.
    case done(lostSessions: [String])
    /// Open a session (on `database`, or the connection's own when nil), hand it over with
    /// ``Core/attachObjectSession(connectionId:database:sessionId:)`` and call again.
    case needsSession(database: String?)
    /// The connection was edited since its session opened: open a new one and browse again.
    case reconnect

    private enum CodingKeys: String, CodingKey {
        case step, lostSessions, database
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .step) {
        case "done": self = .done(lostSessions: try c.decode([String].self, forKey: .lostSessions))
        case "needsSession": self = .needsSession(database: try c.decodeIfPresent(String.self, forKey: .database))
        case "reconnect": self = .reconnect
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .step, in: c, debugDescription: "unknown step \(other)")
        }
    }
}

/// A node of a connection's object tree. The app reads what it draws; the node goes back to the
/// core as it came (menus, copy).
public struct ObjectNode: Codable, Sendable, Hashable, Identifiable {
    public enum NodeType: String, Decodable, Sendable {
        case database, schema, group, object, section, panel, redisDb, action
    }

    public var type: NodeType
    public var key: String
    public var connectionId: String
    /// As shown (a routine with its signature).
    public var name: String
    /// A database the connection's session is on.
    public var current: Bool
    /// A group: the kind it lists (`table`) and how many there are.
    public var groupKind: String?
    public var count: UInt64?
    /// A database, schema or object: its kind (`table`, `materializedView`).
    public var objectKind: String?
    /// An object: its comment.
    public var comment: String?
    /// An object: its flags (`not null`, `unlogged`) and the catalog's short detail.
    public var flags: [String]
    public var detail: String?
    /// Estimated rows and size in bytes, for tables, partitions, materialized views and
    /// PostgreSQL databases; `note` holds the detail's other words (a MySQL engine, a bound).
    public var rowEstimate: UInt64?
    public var sizeBytes: UInt64?
    public var note: String?
    /// Where the node is: its database and schema (an object's own, a group's container, a
    /// schema's database). A database node's database is itself.
    public var placeDatabase: String?
    public var placeSchema: String?
    /// A tool node: what it opens (`keys`, `console`, `notify`, `pubsub`).
    public var action: String?
    /// A Redis database: its key count as shown.
    public var keys: String?
    /// The PostgreSQL database a schema is in.
    public var database: String?
    /// The node as the core wrote it.
    let raw: JSONValue

    public var id: String { key }

    private enum CodingKeys: String, CodingKey {
        case type, key, connectionId, name, current, kind, count, summary, keys, database, action, container
    }

    private struct Place: Decodable {
        var database: String?
        var schema: String?
    }

    private struct Summary: Decodable {
        struct Ref: Decodable {
            var kind: String
            var database: String?
            var schema: String?
        }

        var object: Ref
        var comment: String?
        var flags: [String]
        var detail: String?
        var rowEstimate: UInt64?
        var sizeBytes: UInt64?
        var note: String?
    }

    public init(from decoder: any Decoder) throws {
        raw = try decoder.singleValueContainer().decode(JSONValue.self)
        let c = try decoder.container(keyedBy: CodingKeys.self)
        type = try c.decode(NodeType.self, forKey: .type)
        key = try c.decode(String.self, forKey: .key)
        connectionId = try c.decode(String.self, forKey: .connectionId)
        name = try c.decode(String.self, forKey: .name)
        current = try c.decodeIfPresent(Bool.self, forKey: .current) ?? false
        groupKind = type == .group ? try c.decode(String.self, forKey: .kind) : nil
        count = try c.decodeIfPresent(UInt64.self, forKey: .count)
        let summary = try c.decodeIfPresent(Summary.self, forKey: .summary)
        objectKind = summary?.object.kind
        comment = summary?.comment
        flags = summary?.flags ?? []
        detail = summary?.detail
        rowEstimate = summary?.rowEstimate
        sizeBytes = summary?.sizeBytes
        note = summary?.note
        action = try c.decodeIfPresent(String.self, forKey: .action)
        keys = try c.decodeIfPresent(String.self, forKey: .keys)
        database = type == .schema ? try c.decode(String.self, forKey: .database) : nil
        switch type {
        case .database:
            placeDatabase = name
            placeSchema = nil
        case .schema:
            placeDatabase = database
            placeSchema = name
        case .group:
            let container = try c.decode(Place.self, forKey: .container)
            placeDatabase = container.database
            placeSchema = container.schema
        default:
            placeDatabase = summary?.object.database
            placeSchema = summary?.object.schema
        }
    }

    public func encode(to encoder: any Encoder) throws {
        try raw.encode(to: encoder)
    }

    public static func == (lhs: ObjectNode, rhs: ObjectNode) -> Bool {
        lhs.raw == rhs.raw
    }

    public func hash(into hasher: inout Hasher) {
        hasher.combine(key)
    }
}

/// What a status row shows in place of children that are not there.
public enum ObjectStatus: Decodable, Sendable, Hashable {
    /// Not browsed yet: the row offers to browse.
    case idle
    case loading(message: String)
    /// The load failed: the row offers to retry, or to reconnect when `reconnect`.
    case error(title: String, message: String, reconnect: Bool)
    /// Loaded, and there is nothing.
    case empty

    private enum CodingKeys: String, CodingKey {
        case status, message, title, reconnect
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .status) {
        case "idle": self = .idle
        case "loading": self = .loading(message: try c.decode(String.self, forKey: .message))
        case "error":
            self = .error(
                title: try c.decode(String.self, forKey: .title),
                message: try c.decode(String.self, forKey: .message),
                reconnect: try c.decode(Bool.self, forKey: .reconnect)
            )
        case "empty": self = .empty
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .status, in: c, debugDescription: "unknown status \(other)")
        }
    }
}

/// One item of the sidebar, with its children when expanded (`SidebarItem` in
/// crates/services/src/object_tree/sidebar.rs).
public struct SidebarItem: Decodable, Sendable, Identifiable, Hashable {
    public enum Kind: Sendable, Hashable {
        /// `connections`: in the folder and its subfolders.
        case folder(Folder, connections: Int)
        /// `address` is `host:port`.
        case connection(ConnectionProfile, address: String)
        /// `attached` is true for the copy under its connection.
        case query(SavedQuery, attached: Bool)
        /// With its menu and actions.
        case object(ObjectNode, menu: ObjectMenu)
        /// Stands for the children of `ownerKey` while they are not there. `needsLoad`: nobody
        /// asked for them yet; the app loads them with ``Core/expandObject(connectionId:key:)``.
        case status(ownerKey: String, connectionId: String, state: ObjectStatus, needsLoad: Bool)
    }

    public var key: String
    public var kind: Kind
    /// It has, or may have, children.
    public var expandable: Bool
    public var expanded: Bool
    /// When expanded; else empty.
    public var children: [SidebarItem]

    public var id: String { key }

    private enum CodingKeys: String, CodingKey {
        case key, item, expandable, expanded, children
    }

    private enum ItemKeys: String, CodingKey {
        case type, folder, connections, connection, address, query, attached, node, menu, ownerKey, connectionId, state
        case needsLoad
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        key = try c.decode(String.self, forKey: .key)
        expandable = try c.decode(Bool.self, forKey: .expandable)
        expanded = try c.decode(Bool.self, forKey: .expanded)
        children = try c.decode([SidebarItem].self, forKey: .children)
        let item = try c.nestedContainer(keyedBy: ItemKeys.self, forKey: .item)
        switch try item.decode(String.self, forKey: .type) {
        case "folder":
            kind = .folder(
                try item.decode(Folder.self, forKey: .folder),
                connections: try item.decode(Int.self, forKey: .connections)
            )
        case "connection":
            kind = .connection(
                try item.decode(ConnectionProfile.self, forKey: .connection),
                address: try item.decode(String.self, forKey: .address)
            )
        case "query":
            kind = .query(
                try item.decode(SavedQuery.self, forKey: .query),
                attached: try item.decode(Bool.self, forKey: .attached)
            )
        case "object":
            kind = .object(
                try item.decode(ObjectNode.self, forKey: .node),
                menu: try item.decode(ObjectMenu.self, forKey: .menu)
            )
        case "status":
            kind = .status(
                ownerKey: try item.decode(String.self, forKey: .ownerKey),
                connectionId: try item.decode(String.self, forKey: .connectionId),
                state: try item.decode(ObjectStatus.self, forKey: .state),
                needsLoad: try item.decode(Bool.self, forKey: .needsLoad)
            )
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .type, in: item, debugDescription: "unknown item \(other)")
        }
    }

    public var name: String {
        switch kind {
        case .folder(let folder, _): folder.name
        case .connection(let connection, _): connection.name
        case .query(let query, _): query.name
        case .object(let node, _): node.name
        case .status: ""
        }
    }
}

/// The browser state the connection menu needs.
public struct ObjectsState: Decodable, Sendable, Hashable {
    /// The connection's tree is shown (loading, loaded or failed).
    public var browsing: Bool
    public var includeSystem: Bool
}

/// The id of an object menu entry or default action.
public enum ObjectAction: String, Codable, Sendable, Hashable {
    case overview, open, data, refresh, copyName, copyQualified, browseKeys
}

/// The context menu and actions of an object node's row.
public struct ObjectMenu: Decodable, Sendable, Hashable {
    public struct Item: Decodable, Sendable, Hashable, Identifiable {
        public var id: ObjectAction
        /// In sentence case.
        public var label: String
        public var separatorBefore: Bool
    }

    public var items: [Item]
    /// What Return or a double click runs; nil for nodes that expand instead.
    public var defaultAction: ObjectAction?
    /// A double click opens the row instead of running the default action.
    public var doubleClickExpands: Bool
}

/// The keys to close when a row closes with everything under it.
public struct CollapsePlan: Decodable, Sendable, Hashable {
    /// Folders and connections.
    public var workspace: [String]
    /// Object nodes.
    public var objects: [String]

    public init(workspace: [String], objects: [String]) {
        self.workspace = workspace
        self.objects = objects
    }
}

/// One entry of the overview's picker.
public struct OverviewChoice: Decodable, Sendable, Hashable, Identifiable {
    public var name: String
    public var system: Bool
    public var id: String { name }
}

/// What an overview needs before it can list.
public enum OverviewPrepared: Decodable, Sendable, Hashable {
    /// Open a session on this PostgreSQL database for the object browser, then prepare again.
    case needsSession(database: String)
    case ready(OverviewReady)

    private enum CodingKeys: String, CodingKey {
        case status, database
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .status) {
        case "needsSession": self = .needsSession(database: try c.decode(String.self, forKey: .database))
        case "ready": self = .ready(try OverviewReady(from: decoder))
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .status, in: c, debugDescription: "unknown status \(other)")
        }
    }
}

/// An overview ready to list.
public struct OverviewReady: Decodable, Sendable, Hashable {
    /// The session the lists run on.
    public var sessionId: String
    public var engine: Engine
    /// The PostgreSQL database whose schemas the picker offers; nil when it offers databases.
    public var database: String?
    /// `Schema` or `Database`.
    public var pickerLabel: String
    public var choices: [OverviewChoice]
    /// The entry to start on.
    public var choice: String?
    /// Why the server's capabilities could not be read.
    public var capabilitiesError: String?
}

/// A column the overview sorts by.
public enum OverviewColumn: String, Codable, Sendable, Hashable {
    case name, kind, rows, size, comment
}

/// How the overview sorts.
public struct OverviewSort: Codable, Sendable, Hashable {
    public var column: OverviewColumn
    public var descending: Bool

    public init(column: OverviewColumn = .kind, descending: Bool = false) {
        self.column = column
        self.descending = descending
    }
}

/// Which rows the overview shows.
public struct OverviewFilter: Encodable, Sendable, Hashable {
    /// Matches the name or the comment.
    public var text: String
    /// Kinds to show; empty shows all.
    public var kinds: Set<String>

    public init(text: String = "", kinds: Set<String> = []) {
        self.text = text
        self.kinds = kinds
    }
}

/// One row of the overview.
public struct OverviewRow: Decodable, Sendable, Hashable, Identifiable {
    public var key: String
    /// With a routine's signature.
    public var name: String
    public var kind: String
    /// `Materialized view`.
    public var kindLabel: String
    /// Estimated rows.
    public var rows: UInt64?
    /// Bytes on disk; written with ``ObjectFigures/bytes(_:locale:)``, as in the tree.
    public var size: UInt64?
    public var comment: String?

    public var id: String { key }
}

/// A kind filter chip.
public struct OverviewChip: Decodable, Sendable, Hashable, Identifiable {
    public var kind: String
    /// Plural: `Tables`.
    public var label: String
    public var count: Int
    public var id: String { kind }
}

/// What the overview shows of its listing.
public struct OverviewView: Decodable, Sendable, Hashable {
    /// The rows that pass the filter, in order.
    public var rows: [OverviewRow]
    /// One per kind in the listing.
    public var chips: [OverviewChip]
    /// The kinds the filter applies (chosen kinds that still have rows).
    public var kinds: Set<String>
    /// Rows in the listing.
    public var total: Int
    /// The tree node of each row, in the same order.
    public var nodes: [ObjectNode]
    /// The menu and actions of each row, in the same order.
    public var menus: [ObjectMenu]
}

/// Typed calls of the object browser and the overview.
public extension Core {
    /// Starts browsing a connection, or does nothing while it loads or is loaded.
    /// `includeSystem`: the system object choice to start with (nil: the connection's option).
    static func browseObjects(connectionId: String, includeSystem: Bool? = nil) async throws -> ObjectStep {
        try await call("objects_browse", Browse(connectionId: connectionId, includeSystem: includeSystem))
    }

    /// Hands the browser a session it asked for: the connection's own (`database` nil) or one on
    /// a PostgreSQL database.
    static func attachObjectSession(connectionId: String, database: String?, sessionId: String) async throws {
        let _: Nothing = try await call("objects_attach", Attach(connectionId: connectionId, database: database, sessionId: sessionId))
    }

    /// Loads the children of an expanded node unless they are loaded or loading.
    static func expandObject(connectionId: String, key: String) async throws -> ObjectStep {
        try await call("objects_expand", KeyRequest(connectionId: connectionId, key: key))
    }

    /// Loads a node's children again, or the whole tree with `key` nil.
    static func refreshObjects(connectionId: String, key: String?) async throws -> ObjectStep {
        try await call("objects_refresh", KeyRequest(connectionId: connectionId, key: key))
    }

    /// Tries a failed load again (the tree with `key` nil).
    static func retryObjects(connectionId: String, key: String?) async throws -> ObjectStep {
        try await call("objects_retry", KeyRequest(connectionId: connectionId, key: key))
    }

    /// The session a step asked for could not be opened (the prompt was cancelled).
    static func objectSessionCancelled(connectionId: String, key: String?) async throws {
        let _: Nothing = try await call("objects_session_cancelled", KeyRequest(connectionId: connectionId, key: key))
    }

    /// Stops browsing: forgets the tree and closes the sessions it opened on other databases.
    static func stopBrowsing(connectionId: String) async throws {
        let _: Nothing = try await call("objects_disconnect", ConnectionRequest(connectionId: connectionId))
    }

    /// A session of the connection is gone (lost on a call the browser did not make); the tree
    /// stays and the next load that needs it asks for a new one.
    static func objectSessionGone(connectionId: String, sessionId: String) async throws {
        let _: Nothing = try await call("objects_session_gone", SessionGone(connectionId: connectionId, sessionId: sessionId))
    }

    /// Shows or hides system objects of a connection for this app run, and reloads its tree.
    static func setIncludeSystemObjects(connectionId: String, include: Bool) async throws -> ObjectStep {
        try await call("objects_set_include_system", IncludeSystem(connectionId: connectionId, include: include))
    }

    static func objectsState(connectionId: String) async throws -> ObjectsState {
        try await call("objects_state", ConnectionRequest(connectionId: connectionId))
    }

    /// The sidebar: the workspace tree with the object trees, filtered by `filter`.
    static func sidebarItems(filter: String, expanded: Set<String>, objectExpanded: Set<String>) async throws -> [SidebarItem] {
        try await call("sidebar_items", SidebarRequest(filter: filter, expanded: expanded, objectExpanded: objectExpanded))
    }

    /// What to close when `key` closes with everything under it.
    static func collapsePlan(key: String, expanded: Set<String>, objectExpanded: Set<String>) async throws -> CollapsePlan {
        try await call("sidebar_collapse_plan", CollapseRequest(key: key, expanded: expanded, objectExpanded: objectExpanded))
    }

    /// The text a copy entry puts on the clipboard.
    static func objectCopyText(_ node: ObjectNode, engine: Engine, action: ObjectAction) async throws -> String {
        try await call("object_copy_text", CopyRequest(engine: engine, node: node, action: action))
    }

    /// What an overview of `database` (nil: the session's own) needs before it lists.
    static func prepareOverview(connectionId: String, sessionId: String, database: String?) async throws -> OverviewPrepared {
        try await call("overview_prepare", Prepare(connectionId: connectionId, sessionId: sessionId, database: database))
    }

    /// Lists `choice` (a schema of `database`, or a database) and keeps the rows under the id it
    /// answers, replacing listing `replace`.
    static func listOverview(
        connectionId: String, sessionId: String, database: String?, choice: String, replace: UInt64?
    ) async throws -> UInt64 {
        let listed: Listed = try await call(
            "overview_list",
            ListRequest(connectionId: connectionId, sessionId: sessionId, database: database, choice: choice, replace: replace)
        )
        return listed.id
    }

    static func overviewView(connectionId: String, id: UInt64, sort: OverviewSort, filter: OverviewFilter) async throws -> OverviewView {
        try await call("overview_view", ViewRequest(connectionId: connectionId, id: id, sort: sort, filter: filter))
    }

    static func forgetOverview(_ id: UInt64) async throws {
        let _: Nothing = try await call("overview_forget", IdRequest(id: id))
    }
}

private struct ConnectionRequest: Encodable, Sendable {
    var connectionId: String
}

private struct Attach: Encodable, Sendable {
    var connectionId: String
    var database: String?
    var sessionId: String
}

private struct KeyRequest: Encodable, Sendable {
    var connectionId: String
    var key: String?
}

private struct IncludeSystem: Encodable, Sendable {
    var connectionId: String
    var include: Bool
}

private struct SidebarRequest: Encodable, Sendable {
    var filter: String
    var expanded: Set<String>
    var objectExpanded: Set<String>
}

private struct CollapseRequest: Encodable, Sendable {
    var key: String
    var expanded: Set<String>
    var objectExpanded: Set<String>
}

private struct SessionGone: Encodable, Sendable {
    var connectionId: String
    var sessionId: String
}

private struct Browse: Encodable, Sendable {
    var connectionId: String
    var includeSystem: Bool?
}

private struct CopyRequest: Encodable, Sendable {
    var engine: Engine
    var node: ObjectNode
    var action: ObjectAction
}

private struct Prepare: Encodable, Sendable {
    var connectionId: String
    var sessionId: String
    var database: String?
}

private struct ListRequest: Encodable, Sendable {
    var connectionId: String
    var sessionId: String
    var database: String?
    var choice: String
    var replace: UInt64?
}

private struct Listed: Decodable, Sendable {
    var id: UInt64
}

private struct ViewRequest: Encodable, Sendable {
    var connectionId: String
    var id: UInt64
    var sort: OverviewSort
    var filter: OverviewFilter
}

private struct IdRequest: Encodable, Sendable {
    var id: UInt64
}
