import Foundation

// The query screen's answers (`crates/ffi/src/queries.rs`): a run's view, its values, the
// history and saved queries.

/// A column of a result set.
public struct ResultColumn: Decodable, Sendable, Hashable {
    public var name: String
    /// The server's type name (`int8`, `varchar`).
    public var typeName: String
}

/// How a cell is drawn.
public enum CellKind: String, Decodable, Sendable {
    /// SQL NULL.
    case null
    /// A value the core left out (too large to send); `text` says so.
    case placeholder
    case number, bool, bytes, json, text
}

/// One value, ready to draw.
public struct Cell: Decodable, Sendable, Hashable {
    /// The text to show, cut for the grid.
    public var text: String
    public var kind: CellKind
    /// The value is longer than `text`: the value panel reads it whole (``Core/queryCell``).
    public var more: Bool
}

/// What one statement returned.
public enum ResultView: Decodable, Sendable, Hashable {
    /// Rows, cut to the run's row limit when `truncated`.
    case rows(columns: [ResultColumn], rows: [[Cell]], truncated: Bool)
    /// A statement without rows: its tag (`UPDATE 3`) and the rows it touched.
    case command(tag: String, rowsAffected: UInt64?)

    private enum CodingKeys: String, CodingKey {
        case kind, columns, rows, truncated, tag, rowsAffected
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "rows":
            self = .rows(
                columns: try c.decode([ResultColumn].self, forKey: .columns),
                rows: try c.decode([[Cell]].self, forKey: .rows),
                truncated: try c.decode(Bool.self, forKey: .truncated)
            )
        case "command":
            self = .command(
                tag: try c.decode(String.self, forKey: .tag),
                rowsAffected: try c.decodeIfPresent(UInt64.self, forKey: .rowsAffected)
            )
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "unknown result kind \(other)")
        }
    }
}

/// A notice or warning the server sent during a run.
public struct ServerNotice: Decodable, Sendable, Hashable {
    /// As the server reports it: `NOTICE`, `WARNING`, `Note`.
    public var severity: String
    public var message: String
}

/// What to show for an error.
public struct PresentedError: Decodable, Sendable, Hashable {
    public var title: String
    public var message: String
    public var code: String?
    public var detail: String?
    public var hint: String?

    public init(title: String, message: String, code: String? = nil, detail: String? = nil, hint: String? = nil) {
        self.title = title
        self.message = message
        self.code = code
        self.detail = detail
        self.hint = hint
    }

    /// What to show for an error a call threw.
    public init(_ error: any Error, title: String) {
        if let error = error as? VarveError {
            self.init(title: error.title, message: error.message, code: error.code, detail: error.detail, hint: error.hint)
        } else {
            self.init(title: title, message: error.localizedDescription)
        }
    }
}

/// Where an error points in the editor, in UTF-16 units of the whole editor text.
public struct ErrorMark: Decodable, Sendable, Hashable {
    public var from: Int
    public var to: Int
    /// 1-based.
    public var line: Int
    /// 1-based, in UTF-16 units.
    public var column: Int

    public var range: NSRange { NSRange(location: from, length: max(0, to - from)) }
}

/// A kind of destructive statement and how often the script has it.
public struct StatementCount: Decodable, Sendable, Hashable {
    /// `DELETE without WHERE`.
    public var label: String
    public var count: Int
}

/// What a run shows.
public enum RunView: Decodable, Sendable {
    /// The script ran.
    case done(Done)
    /// The script failed; statements before the failing one may have run.
    case failed(Failed)
    /// The script is destructive on a connection that asks first.
    case confirm(Confirm)

    public struct Done: Decodable, Sendable {
        public var runId: UInt64
        public var results: [ResultView]
        public var notices: [ServerNotice]
        public var elapsedMs: UInt64
        /// `1.50 s`.
        public var elapsed: String
        /// The result to open on; nil opens the messages.
        public var openResult: Int?
    }

    public struct Failed: Decodable, Sendable {
        /// Set when results of completed statements are kept.
        public var runId: UInt64?
        public var error: PresentedError
        public var mark: ErrorMark?
        public var results: [ResultView]
        public var notices: [ServerNotice]
        /// Sentences on what became of the completed statements.
        public var partial: [String]
        /// The session is gone: connect again.
        public var lost: Bool
        /// The user cancelled the run.
        public var cancelled: Bool
    }

    public struct Confirm: Decodable, Sendable {
        public var connectionName: String
        public var environment: ConnectionEnvironment
        public var statements: [StatementCount]
        /// The user types the connection name before Run is enabled.
        public var typedName: Bool
    }

    private enum CodingKeys: String, CodingKey {
        case outcome
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .outcome) {
        case "done": self = .done(try Done(from: decoder))
        case "failed": self = .failed(try Failed(from: decoder))
        case "confirm": self = .confirm(try Confirm(from: decoder))
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .outcome, in: c, debugDescription: "unknown outcome \(other)")
        }
    }
}

/// A file format of an export.
public enum ExportFormat: String, Encodable, Sendable, CaseIterable {
    case csv, json

    public var fileExtension: String { rawValue }
}

/// An export that was written.
public struct Exported: Decodable, Sendable {
    public var bytes: UInt64
    public var rows: UInt64
    /// Cells left out of the file, when there were any.
    public var warning: ExportWarning?
}

public struct ExportWarning: Decodable, Sendable, Hashable {
    public var title: String
    public var message: String
}

/// How an entry of the query history ended.
public enum Outcome: String, Decodable, Sendable {
    case success, failure, cancelled
}

/// An entry of the query history.
public struct HistoryEntry: Decodable, Sendable, Identifiable, Hashable {
    public var id: String
    /// Unix ms.
    public var occurredAt: Int64
    public var outcome: Outcome
    /// `38 ms`.
    public var duration: String?
    public var statement: String?
    /// `query.executed`; shown when no statement was recorded.
    public var action: String

    public var date: Date { Date(timeIntervalSince1970: TimeInterval(occurredAt) / 1000) }
}

/// The save query form, as the user typed it.
public struct SavedQueryForm: Codable, Sendable, Equatable {
    public var name: String
    /// The folder's id; empty for the top level.
    public var folderId: String
    /// Comma separated.
    public var tags: String
    public var sql: String

    public init(name: String = "", folderId: String = "", tags: String = "", sql: String = "") {
        self.name = name
        self.folderId = folderId
        self.tags = tags
        self.sql = sql
    }

    /// The form of a saved query, to save it again.
    public init(_ query: SavedQuery) {
        self.init(name: query.name, folderId: query.folderId ?? "", tags: query.tags.joined(separator: ", "), sql: query.sql)
    }
}

/// What saving a query did.
public enum SaveQueryOutcome: Decodable, Sendable {
    case saved(SavedQuery)
    case invalid([FormIssue])

    private enum CodingKeys: String, CodingKey {
        case outcome, query, issues
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .outcome) {
        case "saved": self = .saved(try c.decode(SavedQuery.self, forKey: .query))
        case "invalid": self = .invalid(try c.decode([FormIssue].self, forKey: .issues))
        case let other:
            throw DecodingError.dataCorruptedError(forKey: .outcome, in: c, debugDescription: "unknown outcome \(other)")
        }
    }
}

public extension Core {
    /// Runs `text` (the selection, else the whole editor) on a session. `doc` is the whole editor
    /// text and `offset` where `text` starts in it (UTF-16 units), so an error marks the editor.
    /// Every failure of the script is a ``RunView/failed(_:)``, not a throw.
    static func run(sessionId: String, text: String, doc: String, offset: Int, confirmed: Bool) async throws -> RunView {
        try await call("query_run", RunRequest(sessionId: sessionId, text: text, doc: doc, offset: offset, confirmed: confirmed))
    }

    /// Asks the server to stop the statement running on a session.
    static func cancelQuery(sessionId: String) async throws {
        _ = try await call("query_cancel", SessionRequest(sessionId: sessionId), as: Nothing.self)
    }

    /// Lets go of a run's values.
    static func forgetRun(_ runId: UInt64) async {
        _ = try? await call("query_forget", RunRequest.Id(runId: runId), as: Nothing.self)
    }

    /// Rows of a result as tab separated text; all rows when `rows` is nil.
    static func copyRows(runId: UInt64, result: Int, rows: [Int]?) async throws -> String {
        try await call("query_copy", CopyRequest(runId: runId, result: result, rows: rows), as: TextAnswer.self).text
    }

    /// The whole text of one value.
    static func queryCell(runId: UInt64, result: Int, row: Int, column: Int) async throws -> String {
        try await call("query_cell", CellRequest(runId: runId, result: result, row: row, column: column), as: TextAnswer.self).text
    }

    /// Writes a result to `url` and records the export. `objects` names what was exported.
    static func export(runId: UInt64, result: Int, format: ExportFormat, to url: URL, objects: [String]) async throws -> Exported {
        try await call(
            "query_export",
            ExportRequest(runId: runId, result: result, format: format, path: url.path(percentEncoded: false), objects: objects)
        )
    }

    /// The statements run on a connection, newest first.
    static func queryHistory(connectionId: String, limit: Int = 200) async throws -> [HistoryEntry] {
        try await call("query_history", HistoryRequest(connectionId: connectionId, limit: limit))
    }

    /// The problems of a save query form; empty when it can be saved.
    static func checkSavedQuery(_ form: SavedQueryForm) async throws -> [FormIssue] {
        try await call("saved_query_check", SavedQueryRequest(form: form), as: IssuesAnswer.self).issues
    }

    /// Saves a query: a new one when `id` is nil.
    static func saveQuery(
        _ form: SavedQueryForm,
        id: String?,
        connectionId: String?,
        database: String?
    ) async throws -> SaveQueryOutcome {
        try await call(
            "saved_query_save",
            SavedQueryRequest(id: id, form: form, connectionId: connectionId, database: database)
        )
    }

    static func deleteQuery(_ id: String) async throws {
        _ = try await call("delete_query", ById(id: id), as: Nothing.self)
    }
}

private nonisolated struct RunRequest: Encodable, Sendable {
    var sessionId: String
    var text: String
    var doc: String
    var offset: Int
    var confirmed: Bool

    struct Id: Encodable, Sendable {
        var runId: UInt64
    }
}

private nonisolated struct SessionRequest: Encodable, Sendable {
    var sessionId: String
}

private nonisolated struct CopyRequest: Encodable, Sendable {
    var runId: UInt64
    var result: Int
    var rows: [Int]?
}

private nonisolated struct CellRequest: Encodable, Sendable {
    var runId: UInt64
    var result: Int
    var row: Int
    var column: Int
}

private nonisolated struct ExportRequest: Encodable, Sendable {
    var runId: UInt64
    var result: Int
    var format: ExportFormat
    var path: String
    var objects: [String]
}

private nonisolated struct HistoryRequest: Encodable, Sendable {
    var connectionId: String
    var limit: Int
}

private nonisolated struct SavedQueryRequest: Encodable, Sendable {
    var id: String?
    var form: SavedQueryForm
    var connectionId: String?
    var database: String?

    init(id: String? = nil, form: SavedQueryForm, connectionId: String? = nil, database: String? = nil) {
        self.id = id
        self.form = form
        self.connectionId = connectionId
        self.database = database
    }
}

private nonisolated struct ById: Encodable, Sendable {
    var id: String
}

private nonisolated struct TextAnswer: Decodable, Sendable {
    var text: String
}

private nonisolated struct IssuesAnswer: Decodable, Sendable {
    var issues: [FormIssue]
}
