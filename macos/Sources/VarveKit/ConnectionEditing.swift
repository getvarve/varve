import Foundation

// The connection editor and the connect flow (crates/ffi/src/connections.rs over
// crates/services/src/connection_form.rs, connection_editor.rs). The core validates, stores and
// decides which typed secret goes where; the app shows the form, the prompts and the outcome.

/// How TLS is used (`TlsMode` in crates/driver).
public enum TLSMode: String, Codable, Sendable, CaseIterable {
    case disable, prefer, require
    case verifyCA = "verify_ca"
    case verifyFull = "verify_full"
}

/// How the SSH tunnel signs in (`SshAuthMethod` in crates/records).
public enum SSHAuth: String, Codable, Sendable, CaseIterable {
    case password
    case keyFile = "key_file"
    case agent
}

/// A secret of a connection (`SecretKindName` in crates/records).
public enum SecretKind: String, Codable, Sendable, CaseIterable {
    case dbPassword = "db_password"
    case sshPassword = "ssh_password"
    case sshKeyPassphrase = "ssh_key_passphrase"
    case tlsKeyPassphrase = "tls_key_passphrase"

    /// The secret's name in a sentence, as the core writes it (`present::secret_label`).
    public var label: String {
        switch self {
        case .dbPassword: "database password"
        case .sshPassword: "SSH password"
        case .sshKeyPassphrase: "SSH key passphrase"
        case .tlsKeyPassphrase: "TLS key passphrase"
        }
    }
}

/// The editor's fields, as text where the user types numbers (`ConnectionForm`).
public struct ConnectionForm: Codable, Sendable, Equatable {
    public var name: String
    /// Empty for the top level.
    public var folderId: String
    /// A color token, empty for none.
    public var color: String
    public var engine: Engine
    public var host: String
    /// Empty for the engine's default port.
    public var port: String
    /// The database (PostgreSQL) or default schema (MySQL, MariaDB).
    public var database: String
    public var username: String
    public var environment: ConnectionEnvironment
    /// Typed here; never loaded from the keychain.
    public var password: String
    public var savePassword: Bool
    public var tls: TLS
    public var ssh: SSH
    public var options: Options

    public struct TLS: Codable, Sendable, Equatable {
        public var mode: TLSMode
        public var caPath: String
        public var clientCertPath: String
        public var clientKeyPath: String
        public var passphrase: String
        public var savePassphrase: Bool
    }

    public struct SSH: Codable, Sendable, Equatable {
        public var enabled: Bool
        public var host: String
        public var port: String
        public var username: String
        public var auth: SSHAuth
        public var keyPath: String
        /// The SSH password or key passphrase.
        public var secret: String
        public var saveSecret: Bool
    }

    public struct Options: Codable, Sendable, Equatable {
        public var readOnly: Bool
        public var confirmDestructive: Bool
        public var statementTimeoutMs: String
        public var keepaliveS: String
        public var initSql: String
        public var showSystemObjects: Bool
        public var redisDb: String
    }

    /// The SSH secret the form asks for, or nil (agent, tunnel off).
    public var sshSecretKind: SecretKind? {
        guard ssh.enabled else { return nil }
        switch ssh.auth {
        case .password: return .sshPassword
        case .keyFile: return .sshKeyPassphrase
        case .agent: return nil
        }
    }
}

/// A broken rule: the field's path (`name`, `tls.clientKeyPath`) and what to show at it.
public struct FormIssue: Codable, Sendable, Equatable, Hashable {
    public var field: String
    public var message: String
}

/// A form to edit: a new one, or a saved profile's.
public struct EditorForm: Decodable, Sendable {
    public var form: ConnectionForm
    /// The paths of the fields that must be filled.
    public var required: [String]
    /// The profile being edited (nil for a new connection).
    public var profile: ConnectionProfile?
}

/// The core's check of a form.
public struct FormCheck: Decodable, Sendable {
    public var issues: [FormIssue]
    public var required: [String]
    /// A hash of what decides the connection (no secret in it); nil while the form has issues.
    public var testKey: String?
}

/// How saving the editor ended.
public enum SaveOutcome: Decodable, Sendable {
    /// Stored. `warning`: shown once (old keychain entries are removed later).
    case saved(profile: ConnectionProfile, warning: String?)
    /// Nothing stored: fields to fix, or a message about the form.
    case invalid(issues: [FormIssue], message: String?)
    /// Failed. `profile` is set when the connection itself was stored.
    case failed(profile: ConnectionProfile?, message: String)

    private enum CodingKeys: String, CodingKey {
        case outcome, profile, warning, issues, message
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .outcome) {
        case "saved":
            self = .saved(
                profile: try c.decode(ConnectionProfile.self, forKey: .profile),
                warning: try c.decodeIfPresent(String.self, forKey: .warning)
            )
        case "invalid":
            self = .invalid(
                issues: try c.decode([FormIssue].self, forKey: .issues),
                message: try c.decodeIfPresent(String.self, forKey: .message)
            )
        case "failed":
            self = .failed(
                profile: try c.decodeIfPresent(ConnectionProfile.self, forKey: .profile),
                message: try c.decode(String.self, forKey: .message)
            )
        case let other:
            throw DecodingError.dataCorruptedError(
                forKey: .outcome, in: c, debugDescription: "unknown save outcome \(other)")
        }
    }
}

/// The server a session or test reached (`ServerInfo` in crates/driver).
public struct ServerInfo: Codable, Sendable, Hashable {
    public var engine: Engine
    /// As reported: `17.2`, `11.4.4-MariaDB`.
    public var version: String
}

/// An open session (`SessionInfo` in crates/services/src/sessions.rs).
public struct SessionInfo: Codable, Sendable, Identifiable, Hashable {
    public var id: String
    public var connectionId: String
    public var engine: Engine
    public var server: ServerInfo
    public var environment: ConnectionEnvironment
    public var database: String?
    public var readOnly: Bool
    /// `user`, `metadata` or `admin`.
    public var purpose: String
}

/// A test that connected.
public struct TestResult: Codable, Sendable, Hashable {
    public var server: ServerInfo
    public var latencyMs: UInt64
}

/// Where a connect stands: done, or waiting for the user.
public enum ConnectStep: Decodable, Sendable {
    /// A session is open. `warnings`: secrets that worked but could not go in the keychain.
    case connected(session: SessionInfo, warnings: [String])
    case tested(result: TestResult, warnings: [String])
    /// Ask for a secret; answer with ``Core/answerConnect(flowId:secret:save:)``.
    case askSecret(SecretRequest)
    /// Ask whether to trust the SSH server's key; answer with ``Core/answerConnect(flowId:trust:)``.
    case trustHostKey(flowId: UInt64, code: String, fingerprints: [String], server: String)
    /// The editor's form has issues; nothing was tried.
    case invalid(issues: [FormIssue])
    /// The editor's test failed: what to show next to the test button.
    case testFailed(title: String, message: String)
    /// The user declined a prompt.
    case cancelled

    private enum CodingKeys: String, CodingKey {
        case state, session, warnings, result, flowId, code, fingerprints, server, issues, title, message
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .state) {
        case "connected":
            self = .connected(
                session: try c.decode(SessionInfo.self, forKey: .session),
                warnings: try c.decode([String].self, forKey: .warnings)
            )
        case "tested":
            self = .tested(
                result: try c.decode(TestResult.self, forKey: .result),
                warnings: try c.decode([String].self, forKey: .warnings)
            )
        case "askSecret":
            self = .askSecret(try SecretRequest(from: decoder))
        case "trustHostKey":
            self = .trustHostKey(
                flowId: try c.decode(UInt64.self, forKey: .flowId),
                code: try c.decode(String.self, forKey: .code),
                fingerprints: try c.decode([String].self, forKey: .fingerprints),
                server: try c.decode(String.self, forKey: .server)
            )
        case "invalid":
            self = .invalid(issues: try c.decode([FormIssue].self, forKey: .issues))
        case "testFailed":
            self = .testFailed(
                title: try c.decode(String.self, forKey: .title),
                message: try c.decode(String.self, forKey: .message)
            )
        case "cancelled":
            self = .cancelled
        case let other:
            throw DecodingError.dataCorruptedError(
                forKey: .state, in: c, debugDescription: "unknown connect state \(other)")
        }
    }
}

/// What a secret prompt asks: the secret, why (the server refused the last one), and what it is
/// for, as rows the core wrote (`Server`, `Through`, `TLS`, `Key file`, `User`).
public struct SecretRequest: Decodable, Sendable, Hashable {
    public var flowId: UInt64
    public var secret: SecretKind
    public var reason: String?
    public var connectionName: String
    public var engine: Engine
    public var details: [Detail]

    public struct Detail: Decodable, Sendable, Hashable {
        public var label: String
        public var value: String
    }
}

/// What a connect is for.
public enum ConnectPurpose: String, Encodable, Sendable {
    case open, test
}

/// Typed calls of the editor and the connect flow.
public extension Core {
    /// An empty form for a new connection of `engine`, inside `folderId`.
    static func newConnectionForm(engine: Engine? = nil, folderId: String? = nil) async throws -> EditorForm {
        try await call("connection_form_new", NewFormRequest(engine: engine, folderId: folderId))
    }

    /// The form of saved connection `id`, without its secrets.
    static func connectionForm(id: String) async throws -> EditorForm {
        try await call("connection_form_load", ById(id: id))
    }

    /// `form` after the user picked `engine`: a port at the old default and fields only the old
    /// engine used are cleared.
    static func switchEngine(of form: ConnectionForm, to engine: Engine) async throws -> EditorForm {
        try await call("connection_form_switch_engine", SwitchEngineRequest(form: form, engine: engine))
    }

    static func checkConnectionForm(_ form: ConnectionForm) async throws -> FormCheck {
        try await call("connection_form_check", FormRequest(id: nil, form: form))
    }

    /// Saves `form` as a new connection, or over `id`.
    static func saveConnectionForm(_ form: ConnectionForm, id: String?) async throws -> SaveOutcome {
        try await call("connection_form_save", FormRequest(id: id, form: form))
    }

    /// Tests `form`: the saved profile when nothing that decides the connection changed, else the
    /// form as it is.
    static func testConnectionForm(_ form: ConnectionForm, id: String?) async throws -> ConnectStep {
        try await call("connection_form_test", FormRequest(id: id, form: form))
    }

    /// Connects saved connection `id`; typed secrets are kept for this app run. With `database`,
    /// opens the session on that database (the object browser's sessions on other PostgreSQL
    /// databases).
    static func connect(_ id: String, purpose: ConnectPurpose = .open, database: String? = nil) async throws -> ConnectStep {
        try await call("connect_start", ConnectStart(connectionId: id, purpose: purpose, database: database))
    }

    static func answerConnect(flowId: UInt64, secret: String, save: Bool) async throws -> ConnectStep {
        try await call("connect_answer", ConnectAnswer(flowId: flowId, secret: .init(value: secret, save: save)))
    }

    static func answerConnect(flowId: UInt64, trust: Bool) async throws -> ConnectStep {
        try await call("connect_answer", ConnectAnswer(flowId: flowId, trust: trust))
    }

    /// The secret prompt of `flowId` was closed.
    static func cancelConnect(flowId: UInt64) async throws -> ConnectStep {
        try await call("connect_answer", ConnectAnswer(flowId: flowId, cancel: true))
    }

    static func closeSession(_ sessionId: String) async throws {
        let _: Nothing = try await call("close_session", SessionIdRequest(sessionId: sessionId))
    }

    static func sessions() async throws -> [SessionInfo] {
        try await call("sessions")
    }

    /// The sessions of `connectionId` running a statement.
    static func busySessions(connectionId: String) async throws -> [String] {
        try await call("busy_sessions", ConnectionIdRequest(connectionId: connectionId))
    }

    static func duplicateConnection(_ id: String) async throws -> ConnectionProfile {
        try await call("duplicate_connection", ById(id: id))
    }

    /// Deletes the connection, its keychain entries and the secrets typed for it.
    static func deleteConnection(_ id: String) async throws {
        let _: Nothing = try await call("delete_connection", ById(id: id))
    }

    /// Removes a saved secret from the keychain.
    static func forgetSecret(_ kind: SecretKind, of id: String) async throws -> ConnectionProfile {
        try await call("forget_secret", ForgetSecretRequest(id: id, kind: kind))
    }
}

private struct NewFormRequest: Encodable, Sendable {
    var engine: Engine?
    var folderId: String?
}

private struct ById: Encodable, Sendable {
    var id: String
}

private struct FormRequest: Encodable, Sendable {
    var id: String?
    var form: ConnectionForm
}

private struct SwitchEngineRequest: Encodable, Sendable {
    var form: ConnectionForm
    var engine: Engine
}

private struct ConnectStart: Encodable, Sendable {
    var connectionId: String
    var purpose: ConnectPurpose
    var database: String?
}

private struct ConnectAnswer: Encodable, Sendable {
    struct Secret: Encodable, Sendable {
        var value: String
        var save: Bool
    }

    var flowId: UInt64
    var secret: Secret?
    var trust: Bool?
    var cancel = false
}

private struct SessionIdRequest: Encodable, Sendable {
    var sessionId: String
}

private struct ConnectionIdRequest: Encodable, Sendable {
    var connectionId: String
}

private struct ForgetSecretRequest: Encodable, Sendable {
    var id: String
    var kind: SecretKind
}
