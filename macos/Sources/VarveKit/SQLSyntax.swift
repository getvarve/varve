import Foundation

/// How the query editor draws a stretch of SQL (`Style` in crates/services/src/sql_syntax).
public enum SyntaxStyle: Int, Sendable, CaseIterable {
    /// Keywords, types and builtins.
    case keyword = 0
    /// Strings and quoted identifiers.
    case string = 1
    /// Numbers, bit literals, `true`, `false`, `null` and `unknown`.
    case number = 2
    /// Comments, in italics.
    case comment = 3
}

/// A coloured stretch of a script, in UTF-16 offsets (`NSString` ranges).
public struct SyntaxSpan: Sendable, Equatable {
    public var range: NSRange
    public var style: SyntaxStyle

    public init(range: NSRange, style: SyntaxStyle) {
        self.range = range
        self.style = style
    }
}

/// The keywords to offer at the cursor (`Completion` in crates/services/src/sql_syntax).
public struct SQLCompletion: Decodable, Sendable, Equatable {
    /// Start of the text the chosen word replaces.
    public var from: Int
    /// End of that text: the cursor.
    public var to: Int
    /// The words, in upper case, best match first.
    public var words: [String]

    /// The text the chosen word replaces.
    public var range: NSRange {
        NSRange(location: from, length: to - from)
    }
}

/// The answer of `sql_highlight`: three numbers per span (start, length, style).
struct HighlightAnswer: Decodable, Sendable {
    var spans: [SyntaxSpan]

    enum CodingKeys: String, CodingKey {
        case spans
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let flat = try container.decode([Int].self, forKey: .spans)
        guard flat.count.isMultiple(of: 3) else {
            throw DecodingError.dataCorruptedError(
                forKey: .spans, in: container, debugDescription: "spans come in threes")
        }
        spans = try stride(from: 0, to: flat.count, by: 3).map { at in
            guard let style = SyntaxStyle(rawValue: flat[at + 2]) else {
                throw DecodingError.dataCorruptedError(
                    forKey: .spans, in: container, debugDescription: "unknown style \(flat[at + 2])")
            }
            return SyntaxSpan(range: NSRange(location: flat[at], length: flat[at + 1]), style: style)
        }
    }
}

/// The answer of `sql_complete`.
struct CompleteAnswer: Decodable, Sendable {
    var completion: SQLCompletion?
}

private struct HighlightRequest: Encodable, Sendable {
    var engine: Engine
    var text: String
}

private struct CompleteRequest: Encodable, Sendable {
    var engine: Engine
    var text: String
    var cursor: Int
    var explicit: Bool
}

public extension Core {
    /// The coloured stretches of a script. Not for Redis, which has no SQL syntax.
    static func sqlHighlight(engine: Engine, text: String) async throws -> [SyntaxSpan] {
        try await call("sql_highlight", HighlightRequest(engine: engine, text: text), as: HighlightAnswer.self).spans
    }

    /// The keywords to offer at `cursor` (a UTF-16 offset); nil when there are none. `explicit`
    /// is a request of the user, which lists every word even when nothing is typed.
    static func sqlComplete(engine: Engine, text: String, cursor: Int, explicit: Bool) async throws -> SQLCompletion? {
        try await call(
            "sql_complete",
            CompleteRequest(engine: engine, text: text, cursor: cursor, explicit: explicit),
            as: CompleteAnswer.self
        ).completion
    }
}
