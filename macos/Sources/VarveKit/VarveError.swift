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
    /// The core's description, in English.
    public var message: String
    /// The whole error as the core sent it.
    public var details: Data

    public init(kind: Kind, message: String) {
        self.kind = kind
        self.message = message
        self.details = Data()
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
    }

    private struct Nested: Decodable {
        var message: String?
        var kind: String?
    }

    public init(from decoder: any Decoder) throws {
        let fields = try Fields(from: decoder)
        kind = Kind(raw: fields.kind)
        message = fields.message
            ?? fields.error?.message
            ?? fields.secret.map { "A \($0.replacingOccurrences(of: "_", with: " ")) is needed." }
            ?? fields.error?.kind
            ?? fields.kind
        let raw = try decoder.singleValueContainer().decode(JSONValue.self)
        details = (try? JSONEncoder().encode(raw)) ?? Data()
    }
}

/// Any JSON value, to keep an error's details as they came.
enum JSONValue: Codable, Equatable, Sendable {
    case null
    case bool(Bool)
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
        case .number(let value): try container.encode(value)
        case .string(let value): try container.encode(value)
        case .array(let value): try container.encode(value)
        case .object(let value): try container.encode(value)
        }
    }
}
