import Foundation

// The services' types as the app reads them. Keys are the camelCase names serde writes
// (crates/records/src/model.rs, crates/services/src/workspace_tree.rs, display.rs). Fields the
// app does not use yet are left out; Decodable ignores them. The editor works on its own form
// (ConnectionEditing.swift), so a profile here holds what the app shows.

/// A database engine (`Engine` in crates/core).
public enum Engine: String, Codable, Sendable, CaseIterable {
    case postgres, mysql, mariadb, redis
}

/// The environment tag of a connection (`Environment` in crates/records).
public enum ConnectionEnvironment: String, Codable, Sendable, CaseIterable {
    case development, test, staging, production
}

/// A folder of the personal workspace.
public struct Folder: Codable, Sendable, Identifiable, Hashable {
    public var id: String
    public var parentId: String?
    public var name: String
    /// A color token (`blue`, `red`, ...), or nil.
    public var color: String?
    public var sortOrder: Int64
}

/// A connection profile.
public struct ConnectionProfile: Codable, Sendable, Identifiable, Hashable {
    public var id: String
    public var folderId: String?
    public var name: String
    public var color: String?
    public var sortOrder: Int64
    public var engine: Engine
    public var host: String
    public var port: UInt16
    /// The database (PostgreSQL) or default schema (MySQL, MariaDB).
    public var database: String?
    public var username: String?
    public var environment: ConnectionEnvironment
    public var tls: TLSSettings
    public var ssh: SSHSettings
    public var options: ConnectionOptions
    /// The secrets saved in the keychain for this profile.
    public var savedSecrets: [SecretKind]
    /// Goes up with every stored edit.
    public var version: Int64

    public struct TLSSettings: Codable, Sendable, Hashable {
        public var mode: TLSMode
        public var clientKeyPath: String?
    }

    public struct SSHSettings: Codable, Sendable, Hashable {
        public var enabled: Bool
        public var host: String
        public var port: UInt16
        public var username: String
        public var auth: SSHAuth
        public var keyPath: String?
    }

    public struct ConnectionOptions: Codable, Sendable, Hashable {
        public var readOnly: Bool
        public var confirmDestructive: Bool
        public var redisDb: UInt16
        /// The object browser shows system schemas and databases.
        public var showSystemObjects: Bool
    }
}

/// A saved query.
public struct SavedQuery: Codable, Sendable, Identifiable, Hashable {
    public var id: String
    public var folderId: String?
    /// The connection it is attached to, if any.
    public var connectionId: String?
    public var database: String?
    public var name: String
    public var sql: String
    public var tags: [String]
}

/// The flat records of the workspace (`Tree` in crates/services/src/commands.rs).
public struct WorkspaceRecords: Codable, Sendable {
    public var folders: [Folder]
    public var connections: [ConnectionProfile]
    public var queries: [SavedQuery]
}

/// One node of the sidebar tree, built by the core (`TreeNode` in
/// crates/services/src/workspace_tree.rs).
public enum TreeNode: Decodable, Sendable, Identifiable, Hashable {
    case folder(key: String, folder: Folder, children: [TreeNode])
    /// `address` is `host:port` as the sidebar shows it.
    case connection(key: String, connection: ConnectionProfile, address: String, children: [TreeNode])
    /// `attached` is true for the copy shown under its connection.
    case query(key: String, query: SavedQuery, attached: Bool)

    public var id: String { key }

    /// Unique among all nodes of a tree.
    public var key: String {
        switch self {
        case .folder(let key, _, _), .connection(let key, _, _, _), .query(let key, _, _): key
        }
    }

    public var name: String {
        switch self {
        case .folder(_, let folder, _): folder.name
        case .connection(_, let connection, _, _): connection.name
        case .query(_, let query, _): query.name
        }
    }

    /// The children, or nil for a node that can have none (a saved query), so `List` shows no
    /// disclosure triangle for it.
    public var children: [TreeNode]? {
        switch self {
        case .folder(_, _, let children): children
        case .connection(_, _, _, let children): children.isEmpty ? nil : children
        case .query: nil
        }
    }

    private enum CodingKeys: String, CodingKey {
        case kind, key, folder, connection, address, query, attached, children
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let key = try c.decode(String.self, forKey: .key)
        switch try c.decode(String.self, forKey: .kind) {
        case "folder":
            self = .folder(
                key: key,
                folder: try c.decode(Folder.self, forKey: .folder),
                children: try c.decode([TreeNode].self, forKey: .children)
            )
        case "connection":
            self = .connection(
                key: key,
                connection: try c.decode(ConnectionProfile.self, forKey: .connection),
                address: try c.decode(String.self, forKey: .address),
                children: try c.decode([TreeNode].self, forKey: .children)
            )
        case "query":
            self = .query(
                key: key,
                query: try c.decode(SavedQuery.self, forKey: .query),
                attached: try c.decode(Bool.self, forKey: .attached)
            )
        case let other:
            throw DecodingError.dataCorruptedError(
                forKey: .kind, in: c, debugDescription: "unknown tree node kind \(other)")
        }
    }
}

/// What the running core reports about itself.
public struct AppInfo: Decodable, Sendable {
    public var version: String
    public var dataDir: String
    public var debugBuild: Bool
}

/// The words for engines and environments (`display_info`, crates/services/src/display.rs).
public struct DisplayInfo: Decodable, Sendable {
    public var engines: [EngineInfo]
    public var environments: [EnvironmentInfo]
    public var tlsModes: [TLSModeInfo]

    public struct TLSModeInfo: Decodable, Sendable, Hashable {
        public var mode: TLSMode
        /// As PostgreSQL writes it: `verify-ca`.
        public var label: String
        public var help: String
    }

    public func tlsMode(_ mode: TLSMode) -> TLSModeInfo? {
        tlsModes.first { $0.mode == mode }
    }

    public struct EngineInfo: Decodable, Sendable, Hashable {
        public var engine: Engine
        /// Two letters: `PG`, `MY`, `MA`, `RD`.
        public var code: String
        public var name: String
        public var versions: String
        /// Used when a profile names no port.
        public var defaultPort: UInt16
    }

    public struct EnvironmentInfo: Decodable, Sendable, Hashable {
        public var environment: ConnectionEnvironment
        public var label: String
        public var short: String
        /// The short word at the end of a connection's row in the sidebar.
        public var tag: String
        public var help: String
    }

    public func engine(_ engine: Engine) -> EngineInfo? {
        engines.first { $0.engine == engine }
    }

    public func environment(_ environment: ConnectionEnvironment) -> EnvironmentInfo? {
        environments.first { $0.environment == environment }
    }
}

/// Typed calls of the methods the app uses.
public extension Core {
    static func appInfo() async throws -> AppInfo {
        try await call("app_info")
    }

    static func displayInfo() async throws -> DisplayInfo {
        try await call("display_info")
    }

    /// The sidebar tree, optionally only the nodes matching `filter` with their ancestors.
    static func workspaceTree(filter: String? = nil) async throws -> [TreeNode] {
        try await call("workspace_tree", WorkspaceTreeRequest(filter: filter))
    }

    static func records() async throws -> WorkspaceRecords {
        try await call("tree")
    }
}

private struct WorkspaceTreeRequest: Encodable, Sendable {
    var filter: String?
}
