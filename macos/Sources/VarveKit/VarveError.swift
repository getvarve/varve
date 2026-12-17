import Foundation

/// An error answer of the core: the services' `CmdError` (`invalid`, `notFound`, `session`,
/// `keychain`, `tunnel`, `secretRequired`, ...) or one of the FFI layer (`badRequest`,
/// `unknownMethod`, `cancelled`, `notStarted`, `alreadyStarted`, `startFailed`, `internal`).
///
/// The whole error stays available as JSON (``details``), because some kinds carry what a screen
/// needs to act on (the SSH host key to trust, the secret to ask for).
public struct VarveError: Error, Sendable, Equatable, Decodable, LocalizedError {
    public enum Kind: Sendable, Equatable {
        case invalid, notFound, session, keychain, tunnel, secretRequired, reconnectRequired
        case readOnly, catalog, live, cancelled, badRequest, unknownMethod, notStarted
        case alreadyStarted, startFailed, `internal`
        /// A kind this app does not know yet.
        case other(String)

        init(raw: String) {
            switch raw {
            case "invalid": self = .invalid
            case "notFound": self = .notFound
            case "session": self = .session
            case "keychain": self = .keychain
            case "tunnel": self = .tunnel
            case "secretRequired": self = .secretRequired
            case "reconnectRequired": self = .reconnectRequired
            case "readOnly": self = .readOnly
            case "catalog": self = .catalog
            case "live": self = .live
            case "cancelled": self = .cancelled
            case "badRequest": self = .badRequest
            case "unknownMethod": self = .unknownMethod
            case "notStarted": self = .notStarted
            case "alreadyStarted": self = .alreadyStarted
            case "startFailed": self = .startFailed
            case "internal": self = .internal
            default: self = .other(raw)
            }
        }
    }

    public var kind: Kind
    /// A few words for an alert's title (`Authentication failed`), from the core's `presented`.
    public var title: String
    /// The core's description, in English.
    public var message: String
    /// The server's error code (`28P01`) or the tunnel's (`host_key_unknown`).
    public var code: String?
    /// The server's detail line.
    public var detail: String?
    /// The server's hint.
    public var hint: String?
    /// The session the call ran on is gone (closed, or its connection dropped): forget it, so
    /// the next call opens a new one.
    public var isLostSession = false
    /// The whole error as the core sent it.
    public var details: Data

    public init(kind: Kind, message: String, title: String = "Something went wrong") {
        self.kind = kind
        self.title = title
        self.message = message
        self.details = Data()
    }

    /// The message with the server's detail and hint under it, for an alert.
    public var fullMessage: String {
        [message, detail, hint.map { "Hint: \($0)" }].compactMap(\.self).joined(separator: "\n\n")
    }

    public var errorDescription: String? { message }

    /// Same kind and message; the details may differ in form.
    public static func == (lhs: VarveError, rhs: VarveError) -> Bool {
        lhs.kind == rhs.kind && lhs.message == rhs.message
    }

    private struct Fields: Decodable {
        var kind: String
        var message: String?
        /// `session`, `catalog` and `live` carry their own error under `error`.
        var error: Nested?
        /// `secretRequired` names the secret.
        var secret: String?
        /// What every interface shows for a services error.
        var presented: Presented?
        /// The session is gone (closed, or its connection dropped).
        var lostSession: Bool?
    }

    private struct Presented: Decodable {
        var title: String
        var message: String
        var code: String?
        var detail: String?
        var hint: String?
    }

    private struct Nested: Decodable {
        var message: String?
        var kind: String?
    }

    public init(from decoder: any Decoder) throws {
        let fields = try Fields(from: decoder)
        kind = Kind(raw: fields.kind)
        title = fields.presented?.title ?? "Something went wrong"
        message = fields.presented?.message
            ?? fields.message
            ?? fields.error?.message
            ?? fields.secret.map { "A \($0.replacingOccurrences(of: "_", with: " ")) is needed." }
            ?? fields.error?.kind
            ?? fields.kind
        code = fields.presented?.code
        detail = fields.presented?.detail
        hint = fields.presented?.hint
        isLostSession = fields.lostSession ?? false
        let raw = try decoder.singleValueContainer().decode(JSONValue.self)
        details = (try? JSONEncoder().encode(raw)) ?? Data()
    }
}

/// Any JSON value, kept as it came: an error's details, or an object tree node the app sends
/// back to the core. Whole numbers stay exact.
enum JSONValue: Codable, Hashable, Sendable {
    case null
    case bool(Bool)
    case integer(Int64)
    case unsigned(UInt64)
    case number(Double)
    case string(String)
    case array([JSONValue])
    case object([String: JSONValue])

    init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let value = try? container.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? container.decode(Int64.self) {
            self = .integer(value)
        } else if let value = try? container.decode(UInt64.self) {
            self = .unsigned(value)
        } else if let value = try? container.decode(Double.self) {
            self = .number(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else if let value = try? container.decode([JSONValue].self) {
            self = .array(value)
        } else {
            self = .object(try container.decode([String: JSONValue].self))
        }
    }

    func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .null: try container.encodeNil()
        case .bool(let value): try container.encode(value)
        case .integer(let value): try container.encode(value)
        case .unsigned(let value): try container.encode(value)
        case .number(let value): try container.encode(value)
        case .string(let value): try container.encode(value)
        case .array(let value): try container.encode(value)
        case .object(let value): try container.encode(value)
        }
    }
}
