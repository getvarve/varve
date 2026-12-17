import AppKit
import Foundation
import Observation
import VarveKit

/// One query editor: its text, the connection it runs on, and what its last run showed.
///
/// The app keeps one per connection (its scratch editor) and one per opened saved query, so the
/// text and results stay while the user looks at something else.
@Observable
final class QueryEditorModel {
    /// What this editor belongs to: `connection:<id>` for a connection's scratch editor,
    /// `query:<id>` for a saved query.
    var key: String
    /// The connection it runs on; nil for a saved query that is attached to none until the user
    /// picks one.
    var connectionId: String?
    /// The saved query this editor edits, once it is saved.
    private(set) var savedQuery: SavedQuery?

    /// The editor's text.
    var text: String {
        didSet {
            if text != oldValue { mark = nil }
        }
    }
    /// The selected range, in UTF-16 units.
    var selection = NSRange(location: 0, length: 0)
    /// The last text set from outside the editor (history, a reloaded saved query); the editor
    /// view puts it in as one undoable change.
    private(set) var replacement: Replacement?

    /// A run is in progress.
    private(set) var running = false
    /// The run asked the server to stop.
    private(set) var cancelling = false
    /// What the last run showed.
    private(set) var outcome: Outcome?
    /// The shown result: an index into the outcome's results, or nil for the messages.
    var shownResult: Int?
    /// Where the last error points in the text; cleared when the text changes.
    private(set) var mark: ErrorMark?
    /// A destructive script waiting for the user to confirm.
    var confirming: Confirmation?
    /// The save query sheet, while it is open.
    var saving: SaveRequest?
    /// The history inspector is shown.
    var showsHistory = false
    private(set) var history: [HistoryEntry] = []
    private(set) var historyProblem: String?
    private(set) var loadingHistory = false

    private var runTask: Task<Void, Never>?

    struct Replacement: Equatable {
        let id = UUID()
        var text: String
    }

    /// A finished or failed run.
    struct Outcome {
        var runId: UInt64?
        var results: [ResultView]
        var notices: [ServerNotice]
        var elapsed: String?
        var error: PresentedError?
        var partial: [String]
        /// The session was gone.
        var lost: Bool
        /// The user cancelled the run: shown as a message, not as an error.
        var cancelled = false
    }

    struct Confirmation: Identifiable {
        let id = UUID()
        var details: RunView.Confirm
        var request: RunRequest
    }

    /// What one run sends.
    struct RunRequest {
        var text: String
        var doc: String
        var offset: Int
    }

    struct SaveRequest: Identifiable {
        let id = UUID()
        var form: SavedQueryForm
        var issues: [FormIssue] = []
        var problem: String?
    }

    init(key: String, connectionId: String?, savedQuery: SavedQuery? = nil) {
        self.key = key
        self.connectionId = connectionId
        self.savedQuery = savedQuery
        self.text = savedQuery?.sql ?? ""
    }

    /// Takes the stored version of the saved query; the text follows when it had no edits.
    func refresh(from query: SavedQuery) {
        guard let savedQuery, savedQuery != query else { return }
        if text == savedQuery.sql, query.sql != text {
            put(query.sql)
        }
        self.savedQuery = query
        if connectionId == nil { connectionId = query.connectionId }
    }

    /// The text differs from the saved query's.
    var hasUnsavedEdits: Bool {
        guard let savedQuery else { return false }
        return text != savedQuery.sql
    }

    /// What Run sends: the selection, else the whole text, with where it starts.
    var runRequest: RunRequest? {
        let whole = text as NSString
        let range = selection.length > 0 && NSMaxRange(selection) <= whole.length
            ? selection
            : NSRange(location: 0, length: whole.length)
        let part = whole.substring(with: range)
        guard !part.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return RunRequest(text: part, doc: text, offset: range.location)
    }

    /// Runs the selection or the whole text, connecting first when needed.
    func run(in app: AppModel) {
        guard !running, let request = runRequest else { return }
        start(request, confirmed: false, in: app)
    }

    /// Runs a script the user confirmed.
    func runConfirmed(_ confirmation: Confirmation, in app: AppModel) {
        confirming = nil
        start(confirmation.request, confirmed: true, in: app)
    }

    /// Asks the server to stop the running statement; the run then ends as cancelled.
    func cancel(in app: AppModel) {
        guard running, !cancelling, let connectionId, let session = app.session(of: connectionId) else { return }
        cancelling = true
        Task {
            do {
                try await Core.cancelQuery(sessionId: session.id)
            } catch {
                cancelling = false
                app.alert = AlertMessage(title: "Could not cancel the query", message: error.localizedDescription)
            }
        }
    }

    private func start(_ request: RunRequest, confirmed: Bool, in app: AppModel) {
        guard let connectionId else { return }
        running = true
        cancelling = false
        runTask = Task {
            defer {
                running = false
                cancelling = false
            }
            guard let session = await app.ensureSession(connectionId) else { return }
            do {
                let view = try await Core.run(
                    sessionId: session.id,
                    text: request.text,
                    doc: request.doc,
                    offset: request.offset,
                    confirmed: confirmed
                )
                show(view, request: request, connectionId: connectionId, in: app)
            } catch {
                show(failure: PresentedError(error, title: "Could not run the query"))
            }
        }
    }

    private func show(_ view: RunView, request: RunRequest, connectionId: String, in app: AppModel) {
        switch view {
        case .done(let done):
            replaceOutcome(Outcome(
                runId: done.runId,
                results: done.results,
                notices: done.notices,
                elapsed: done.elapsed,
                error: nil,
                partial: [],
                lost: false
            ))
            shownResult = done.openResult
            mark = nil
        case .failed(let failed):
            replaceOutcome(Outcome(
                runId: failed.runId,
                results: failed.results,
                notices: failed.notices,
                elapsed: nil,
                error: failed.error,
                partial: failed.partial,
                lost: failed.lost,
                cancelled: failed.cancelled
            ))
            shownResult = nil
            // The text may have changed while the query ran; the mark is for the text it ran.
            mark = text == request.doc ? failed.mark : nil
            if failed.lost {
                app.sessionLost(connectionId)
            }
        case .confirm(let confirm):
            confirming = Confirmation(details: confirm, request: request)
        }
    }

    private func show(failure: PresentedError) {
        replaceOutcome(Outcome(runId: nil, results: [], notices: [], elapsed: nil, error: failure, partial: [], lost: false))
        shownResult = nil
    }

    private func replaceOutcome(_ next: Outcome) {
        if let old = outcome?.runId {
            Task { await Core.forgetRun(old) }
        }
        outcome = next
    }

    /// Lets go of the kept values; call when the editor closes.
    func close() {
        runTask?.cancel()
        if let runId = outcome?.runId {
            Task { await Core.forgetRun(runId) }
        }
    }

    // MARK: Values

    /// Copies rows of the shown result (all when `rows` is empty) as tab separated text.
    func copy(rows: Set<Int>, in app: AppModel) {
        guard let runId = outcome?.runId, let result = shownResult else { return }
        let picked = rows.isEmpty ? nil : rows.sorted()
        Task {
            do {
                let text = try await Core.copyRows(runId: runId, result: result, rows: picked)
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(text, forType: .string)
            } catch {
                app.alert = AlertMessage(title: "Could not copy the rows", message: error.localizedDescription)
            }
        }
    }

    /// The whole value of a cell.
    func fullValue(row: Int, column: Int) async throws -> String {
        guard let runId = outcome?.runId, let result = shownResult else {
            throw VarveError(kind: .notFound, message: "That result is no longer kept. Run the query again.")
        }
        return try await Core.queryCell(runId: runId, result: result, row: row, column: column)
    }

    /// Asks where to save the shown result, writes it and says what was left out.
    func export(_ format: ExportFormat, title: String, in app: AppModel) {
        guard let runId = outcome?.runId, let result = shownResult else { return }
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "\(title).\(format.fileExtension)"
        panel.allowedContentTypes = [format == .csv ? .commaSeparatedText : .json]
        panel.canCreateDirectories = true
        guard panel.runModal() == .OK, let url = panel.url else { return }
        Task {
            do {
                let exported = try await Core.export(runId: runId, result: result, format: format, to: url, objects: [title])
                if let warning = exported.warning {
                    app.alert = AlertMessage(title: warning.title, message: warning.message)
                }
            } catch {
                app.alert = AlertMessage(title: "Could not export the result", message: error.localizedDescription)
            }
        }
    }

    // MARK: History

    func toggleHistory() {
        showsHistory.toggle()
        if showsHistory { Task { await loadHistory() } }
    }

    func loadHistory() async {
        guard let connectionId else {
            history = []
            return
        }
        loadingHistory = true
        defer { loadingHistory = false }
        do {
            history = try await Core.queryHistory(connectionId: connectionId)
            historyProblem = nil
        } catch {
            historyProblem = error.localizedDescription
        }
    }

    /// Puts a statement from the history in the editor, as one undoable change.
    func load(_ statement: String) {
        put(statement)
    }

    /// Sets the text; the editor view makes it one undoable change.
    private func put(_ next: String) {
        text = next
        replacement = Replacement(text: next)
    }

    // MARK: Saving

    /// Saves the text to the saved query, or asks for a name when there is none yet.
    func save(in app: AppModel) {
        if let savedQuery {
            var form = SavedQueryForm(savedQuery)
            form.sql = text
            Task { await store(form, id: savedQuery.id, in: app) }
        } else {
            saving = SaveRequest(form: SavedQueryForm(sql: text))
        }
    }

    /// Asks for a name and folder, also for a query that is saved already.
    func saveAs() {
        var form = savedQuery.map(SavedQueryForm.init) ?? SavedQueryForm()
        form.sql = text
        if savedQuery != nil { form.name = "" }
        saving = SaveRequest(form: form)
    }

    /// Saves the sheet's form.
    func submit(_ request: SaveRequest, in app: AppModel) async {
        var form = request.form
        form.sql = text
        await store(form, id: nil, in: app)
    }

    private func store(_ form: SavedQueryForm, id: String?, in app: AppModel) async {
        let database = connectionId.flatMap { app.session(of: $0)?.database }
        do {
            switch try await Core.saveQuery(form, id: id, connectionId: connectionId, database: database) {
            case .saved(let query):
                let isNew = savedQuery?.id != query.id
                savedQuery = query
                saving = nil
                await app.reload()
                if isNew { app.adopt(self, as: query) }
            case .invalid(let issues):
                if saving == nil {
                    saving = SaveRequest(form: form)
                }
                saving?.issues = issues
            }
        } catch {
            if saving != nil {
                saving?.problem = error.localizedDescription
            } else {
                app.alert = AlertMessage(title: "Could not save the query", message: error.localizedDescription)
            }
        }
    }

}
