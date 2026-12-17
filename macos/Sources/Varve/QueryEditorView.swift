import SwiftUI
import VarveKit

/// A query editor: the SQL above, what the last run returned below.
struct QueryEditorView: View {
    @Environment(AppModel.self) private var app
    @Bindable var model: QueryEditorModel
    /// The name shown in the title and used for exports.
    let title: String

    var body: some View {
        VSplitView {
            SQLEditor(model: model, engine: model.connectionId.flatMap { app.connection($0)?.engine })
                .frame(maxWidth: .infinity, minHeight: 120, idealHeight: 260)
            ResultsPane(model: model, title: title)
                .frame(maxWidth: .infinity, minHeight: 160, idealHeight: 320)
        }
        .navigationTitle(title)
        .navigationSubtitle(subtitle)
        .toolbar { toolbar }
        .inspector(isPresented: $model.showsHistory) {
            HistoryInspector(model: model)
                .inspectorColumnWidth(min: 240, ideal: 300, max: 440)
        }
        .sheet(item: $model.confirming) { confirmation in
            DestructiveConfirmSheet(confirmation: confirmation) { confirmed in
                if confirmed {
                    model.runConfirmed(confirmation, in: app)
                } else {
                    model.confirming = nil
                }
            }
        }
        .sheet(item: $model.saving) { request in
            SaveQuerySheet(model: model, request: request)
        }
    }

    private var subtitle: String {
        guard let connectionId = model.connectionId, let connection = app.connection(connectionId) else {
            return "No connection"
        }
        // A connection's own editor has the connection's name as its title: say how it is.
        if model.savedQuery == nil {
            if let session = app.session(of: connectionId) {
                let engine = app.display?.engine(session.server.engine)?.name ?? session.server.engine.rawValue
                return "\(engine) \(session.server.version)"
            }
            return app.connecting.contains(connectionId) ? "Connecting…" : "Not connected"
        }
        if model.hasUnsavedEdits {
            return "\(connection.name), edited"
        }
        return connection.name
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        ToolbarItemGroup {
            if model.savedQuery != nil, model.savedQuery?.connectionId == nil {
                ConnectionMenu(model: model)
            }
            if model.running {
                Button("Cancel", systemImage: "stop.fill") { model.cancel(in: app) }
                    .help("Ask the server to stop the query (⌘.)")
                    .keyboardShortcut(".", modifiers: .command)
                    .disabled(model.cancelling)
            } else {
                Button("Run", systemImage: "play.fill") { model.run(in: app) }
                    .help("Run the selection, or the whole script when nothing is selected (⌘↩)")
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(model.connectionId == nil || model.runRequest == nil)
            }
        }
        ToolbarItemGroup {
            Menu {
                Button("Save query as…") { model.saveAs() }
                    .disabled(model.text.isEmpty)
            } label: {
                Label("Save query", systemImage: "square.and.arrow.down")
            } primaryAction: {
                model.save(in: app)
            }
            .help("Save the query (⌘S)")
            .keyboardShortcut("s", modifiers: .command)
            .disabled(model.text.isEmpty)
            Button("History", systemImage: "clock.arrow.circlepath") { model.toggleHistory() }
                .help("Statements run on this connection")
                .disabled(model.connectionId == nil)
        }
    }
}

/// Picks the connection of a saved query that is attached to none.
private struct ConnectionMenu: View {
    @Environment(AppModel.self) private var app
    @Bindable var model: QueryEditorModel

    var body: some View {
        Picker("Connection", selection: $model.connectionId) {
            Text("Choose a connection").tag(String?.none)
            ForEach(app.connections) { connection in
                Text(connection.name).tag(Optional(connection.id))
            }
        }
        .pickerStyle(.menu)
        .help("The connection the query runs on")
        .disabled(model.running)
    }
}

// MARK: - Results

/// The results of the last run: one tab per statement plus the messages.
private struct ResultsPane: View {
    @Environment(AppModel.self) private var app
    @Bindable var model: QueryEditorModel
    let title: String

    var body: some View {
        VStack(spacing: 0) {
            if let outcome = model.outcome {
                ResultsBar(model: model, outcome: outcome, title: title)
                Divider()
                if let index = model.shownResult, outcome.results.indices.contains(index) {
                    switch outcome.results[index] {
                    case .rows(let columns, let rows, _):
                        ResultGrid(model: model, columns: columns, rows: rows)
                            .id("\(outcome.runId ?? 0)-\(index)")
                    case .command(let tag, let rowsAffected):
                        CommandResult(tag: tag, rowsAffected: rowsAffected)
                    }
                } else {
                    MessagesView(model: model, outcome: outcome)
                }
            } else if model.running {
                ProgressView("Running…")
                    .controlSize(.small)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ContentUnavailableView {
                    Label("No results yet", systemImage: "tablecells")
                } description: {
                    Text("Run the script to see what it returns.")
                }
            }
        }
        .overlay(alignment: .topTrailing) {
            if model.running, model.outcome != nil {
                ProgressView()
                    .controlSize(.small)
                    .padding(8)
            }
        }
    }
}

/// The result tabs, the size of the shown result, and its actions.
private struct ResultsBar: View {
    @Environment(AppModel.self) private var app
    @Bindable var model: QueryEditorModel
    let outcome: QueryEditorModel.Outcome
    let title: String

    var body: some View {
        HStack(spacing: 12) {
            if outcome.results.count < 5 {
                picker.pickerStyle(.segmented)
            } else {
                picker.pickerStyle(.menu)
            }
            Spacer()
            if let summary {
                Text(summary)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
            }
            if isRows, outcome.runId != nil {
                Button("Copy", systemImage: "doc.on.doc") { model.copy(rows: [], in: app) }
                    .help("Copy all rows as tab separated text")
                    .labelStyle(.iconOnly)
                Menu {
                    ForEach(ExportFormat.allCases, id: \.self) { format in
                        Button(format == .csv ? "CSV…" : "JSON…") {
                            model.export(format, title: title, in: app)
                        }
                    }
                } label: {
                    Label("Export", systemImage: "square.and.arrow.up")
                }
                .menuIndicator(.hidden)
                .fixedSize()
                .help("Save the rows to a file")
            }
        }
        .buttonStyle(.borderless)
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
    }

    private var picker: some View {
        Picker("Result", selection: $model.shownResult) {
            ForEach(outcome.results.indices, id: \.self) { index in
                Text(label(of: outcome.results[index], at: index)).tag(Optional(index))
            }
            Text(messagesLabel).tag(Int?.none)
        }
        .labelsHidden()
        .fixedSize()
    }

    private var isRows: Bool {
        guard let index = model.shownResult, outcome.results.indices.contains(index),
              case .rows = outcome.results[index] else { return false }
        return true
    }

    private var messagesLabel: String {
        outcome.error == nil || outcome.cancelled ? "Messages" : "Error"
    }

    private func label(of result: ResultView, at index: Int) -> String {
        switch result {
        case .rows: outcome.results.count == 1 ? "Result" : "Result \(index + 1)"
        case .command(let tag, _): tag
        }
    }

    private var summary: String? {
        var parts: [String] = []
        if let index = model.shownResult, outcome.results.indices.contains(index),
           case .rows(_, let rows, let truncated) = outcome.results[index]
        {
            let count = rows.count.formatted()
            parts.append(rows.count == 1 ? "1 row" : "\(count) rows")
            if truncated { parts.append("more on the server") }
        }
        if let elapsed = outcome.elapsed { parts.append(elapsed) }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }
}

/// A statement without rows.
private struct CommandResult: View {
    let tag: String
    let rowsAffected: UInt64?

    var body: some View {
        ContentUnavailableView {
            Label(tag, systemImage: "checkmark.circle")
        } description: {
            if let rowsAffected {
                Text(rowsAffected == 1 ? "1 row affected" : "\(rowsAffected.formatted()) rows affected")
            }
        }
    }
}

/// One row of the grid.
private struct GridRow: Identifiable {
    let id: Int
    let cells: [Cell]
}

/// One column of the grid.
private struct GridColumn: Identifiable {
    let id: Int
    let column: ResultColumn
}

/// The rows of a result.
private struct ResultGrid: View {
    @Environment(AppModel.self) private var app
    @Bindable var model: QueryEditorModel
    private let columns: [GridColumn]
    private let rows: [GridRow]
    @State private var selection = Set<Int>()
    @State private var inspected: InspectedRow?

    init(model: QueryEditorModel, columns: [ResultColumn], rows: [[Cell]]) {
        self.model = model
        self.columns = columns.enumerated().map { GridColumn(id: $0.offset, column: $0.element) }
        self.rows = rows.enumerated().map { GridRow(id: $0.offset, cells: $0.element) }
    }

    var body: some View {
        Table(rows, selection: $selection) {
            TableColumnForEach(columns) { column in
                TableColumn(column.column.name) { row in
                    CellText(cell: row.cells[column.id])
                }
                .width(min: 48, ideal: 140)
            }
        }
        .font(.body.monospaced())
        .contextMenu(forSelectionType: Int.self) { picked in
            Button(picked.count > 1 ? "Copy rows" : "Copy row") { model.copy(rows: picked, in: app) }
            if picked.count == 1, let row = picked.first {
                Button("Show row…") { inspected = InspectedRow(row: row) }
            }
        } primaryAction: { picked in
            if let row = picked.first { inspected = InspectedRow(row: row) }
        }
        .onCopyCommand {
            // The full values come from the core, so the pasteboard is written when they arrive.
            model.copy(rows: selection, in: app)
            return []
        }
        .sheet(item: $inspected) { inspected in
            RowInspector(model: model, columns: columns.map(\.column), cells: rows[inspected.row].cells, row: inspected.row)
        }
    }
}

private struct InspectedRow: Identifiable {
    let row: Int
    var id: Int { row }
}

/// A value in the grid.
private struct CellText: View {
    let cell: Cell

    var body: some View {
        switch cell.kind {
        case .null:
            Text(cell.text)
                .foregroundStyle(.tertiary)
                .italic()
        case .placeholder:
            Text(cell.text)
                .foregroundStyle(.secondary)
                .italic()
        case .number:
            Text(cell.text)
                .monospacedDigit()
                .frame(maxWidth: .infinity, alignment: .trailing)
        case .bool, .bytes:
            Text(cell.text)
                .foregroundStyle(.secondary)
        case .json, .text:
            Text(cell.text)
                .lineLimit(1)
        }
    }
}

/// Every value of one row, whole.
private struct RowInspector: View {
    @Environment(\.dismiss) private var dismiss
    let model: QueryEditorModel
    let columns: [ResultColumn]
    let cells: [Cell]
    let row: Int
    @State private var full: [Int: String] = [:]
    @State private var problem: String?

    var body: some View {
        VStack(spacing: 0) {
            SheetTitle("Row \(row + 1)")
            Form {
                ForEach(columns.indices, id: \.self) { index in
                    LabeledContent {
                        Text(full[index] ?? cells[index].text)
                            .font(.body.monospaced())
                            .foregroundStyle(cells[index].kind == .null ? .tertiary : .primary)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    } label: {
                        Text(columns[index].name)
                            .help(columns[index].typeName)
                    }
                }
                if let problem {
                    Text(problem)
                        .foregroundStyle(.red)
                }
            }
            .formStyle(.grouped)
            HStack {
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
            .padding(16)
        }
        .frame(width: 560, height: 520)
        .task {
            for index in cells.indices where cells[index].more {
                do {
                    full[index] = try await model.fullValue(row: row, column: index)
                } catch {
                    problem = error.localizedDescription
                }
            }
        }
    }
}

/// The error, what became of the statements that ran, and the server's notices.
private struct MessagesView: View {
    @Environment(AppModel.self) private var app
    let model: QueryEditorModel
    let outcome: QueryEditorModel.Outcome

    var body: some View {
        List {
            if outcome.cancelled {
                Section {
                    Label("The query was cancelled.", systemImage: "stop.circle")
                        .foregroundStyle(.secondary)
                        .padding(.vertical, 4)
                }
            } else if let error = outcome.error {
                Section {
                    VStack(alignment: .leading, spacing: 6) {
                        Label(error.title, systemImage: "exclamationmark.octagon.fill")
                            .foregroundStyle(.red)
                            .font(.headline)
                        Text(error.message)
                            .textSelection(.enabled)
                        if let detail = error.detail {
                            Text(detail)
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }
                        if let hint = error.hint {
                            Text("Hint: \(hint)")
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }
                        if let mark = model.mark {
                            Text("Line \(mark.line), column \(mark.column)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        if let code = error.code {
                            Text(codeLabel(code))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }
                        if outcome.lost {
                            Text("The connection was lost. Run again to connect.")
                                .foregroundStyle(.secondary)
                        }
                    }
                    .padding(.vertical, 4)
                }
            }
            if !outcome.partial.isEmpty {
                Section("Before the failure") {
                    ForEach(outcome.partial, id: \.self) { sentence in
                        Text(sentence)
                    }
                }
            }
            if !outcome.notices.isEmpty {
                Section("Server messages") {
                    ForEach(outcome.notices.indices, id: \.self) { index in
                        let notice = outcome.notices[index]
                        HStack(alignment: .firstTextBaseline) {
                            Text(notice.severity)
                                .font(.caption.monospaced())
                                .foregroundStyle(.secondary)
                                .frame(width: 70, alignment: .leading)
                            Text(notice.message)
                                .textSelection(.enabled)
                        }
                    }
                }
            }
            if outcome.error == nil, !outcome.cancelled, outcome.notices.isEmpty {
                Section {
                    Text(doneSentence)
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    /// The server's error code with what kind of code it is.
    private func codeLabel(_ code: String) -> String {
        switch model.connectionId.flatMap({ app.connection($0)?.engine }) {
        case .postgres: "SQLSTATE \(code)"
        case .mysql, .mariadb: "Error \(code)"
        case .redis, nil: "Error code \(code)"
        }
    }

    private var doneSentence: String {
        let count = outcome.results.count
        let statements = count == 1 ? "1 statement" : "\(count) statements"
        if let elapsed = outcome.elapsed {
            return "\(statements) ran in \(elapsed), without messages from the server."
        }
        return "\(statements) ran, without messages from the server."
    }
}

// MARK: - History

private struct HistoryInspector: View {
    let model: QueryEditorModel

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("History")
                    .font(.headline)
                Spacer()
                Button("Refresh", systemImage: "arrow.clockwise") {
                    Task { await model.loadHistory() }
                }
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
                .help("Load the history again")
                .disabled(model.loadingHistory)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            Divider()
            content
                .frame(maxHeight: .infinity)
        }
    }

    @ViewBuilder
    private var content: some View {
        if let problem = model.historyProblem {
            ContentUnavailableView("Could not load the history", systemImage: "exclamationmark.triangle", description: Text(problem))
        } else if model.history.isEmpty, !model.loadingHistory {
            ContentUnavailableView {
                Label("No history yet", systemImage: "clock")
            } description: {
                Text("Statements you run on this connection appear here.")
            }
        } else {
            List(model.history) { entry in
                HistoryRow(entry: entry)
                    .contentShape(Rectangle())
                    .onTapGesture(count: 2) {
                        if let statement = entry.statement { model.load(statement) }
                    }
                    .contextMenu {
                        Button("Load into the editor") {
                            if let statement = entry.statement { model.load(statement) }
                        }
                        .disabled(entry.statement == nil)
                    }
                    .help(entry.statement == nil ? "The statement text was not recorded" : "Double-click to load it into the editor")
            }
        }
    }
}

private struct HistoryRow: View {
    let entry: HistoryEntry

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Image(systemName: "circle.fill")
                    .font(.system(size: 6))
                    .foregroundStyle(tint)
                    .accessibilityHidden(true)
                Text(outcome)
                Text(entry.date, format: .dateTime.year().month().day().hour().minute().second())
                    .foregroundStyle(.secondary)
                if let duration = entry.duration {
                    Text(duration)
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                }
            }
            .font(.caption)
            Text(entry.statement ?? entry.action)
                .font(.callout.monospaced())
                .lineLimit(3)
                .foregroundStyle(entry.statement == nil ? .secondary : .primary)
        }
        .padding(.vertical, 2)
    }

    private var outcome: String {
        switch entry.outcome {
        case .success: "Succeeded"
        case .failure: "Failed"
        case .cancelled: "Cancelled"
        }
    }

    private var tint: Color {
        switch entry.outcome {
        case .success: .green
        case .failure: .red
        case .cancelled: .orange
        }
    }
}

// MARK: - Sheets

/// Asks before destructive statements run on a connection that wants that; production asks
/// for the connection's name.
private struct DestructiveConfirmSheet: View {
    let confirmation: QueryEditorModel.Confirmation
    let done: (Bool) -> Void
    @State private var typed = ""

    private var details: RunView.Confirm { confirmation.details }

    private var enabled: Bool {
        guard details.typedName else { return true }
        let name = details.connectionName.trimmingCharacters(in: .whitespaces)
        return !name.isEmpty && typed.trimmingCharacters(in: .whitespaces) == name
    }

    var body: some View {
        VStack(spacing: 0) {
            SheetTitle("Run destructive statements on \(details.connectionName)?")
            Form {
                Section {
                    LabeledContent("Environment") {
                        EnvironmentTag(environment: details.environment)
                    }
                    Text("This script contains statements that remove or overwrite data. They run on **\(details.connectionName)** as soon as you confirm.")
                }
                Section("Destructive statements") {
                    ForEach(details.statements, id: \.label) { statement in
                        HStack {
                            Text(statement.label)
                                .font(.body.monospaced())
                            Spacer()
                            if statement.count > 1 {
                                Text("× \(statement.count)")
                                    .foregroundStyle(.secondary)
                                    .monospacedDigit()
                            }
                        }
                    }
                }
                if details.typedName {
                    Section("Type the connection name to confirm") {
                        TextField("Connection name", text: $typed, prompt: Text(details.connectionName))
                            .labelsHidden()
                            .font(.body.monospaced())
                            .autocorrectionDisabled()
                            .onSubmit { if enabled { done(true) } }
                    }
                }
            }
            .formStyle(.grouped)
            HStack {
                Spacer()
                Button("Cancel") { done(false) }
                    .keyboardShortcut(.cancelAction)
                Button("Run", role: .destructive) { done(true) }
                    .buttonStyle(.borderedProminent)
                    .tint(.red)
                    .keyboardShortcut(details.typedName ? nil : .defaultAction)
                    .disabled(!enabled)
                    .help(enabled ? "" : "Type the connection name first")
            }
            .padding(16)
        }
        .frame(width: 520)
    }
}

/// Names a query and puts it in a folder.
private struct SaveQuerySheet: View {
    @Environment(AppModel.self) private var app
    let model: QueryEditorModel
    @State var request: QueryEditorModel.SaveRequest
    @State private var saving = false

    init(model: QueryEditorModel, request: QueryEditorModel.SaveRequest) {
        self.model = model
        _request = State(initialValue: request)
    }

    var body: some View {
        VStack(spacing: 0) {
            SheetTitle("Save query")
            Form {
                Section {
                    FormField("Name", issue: issue("name")) {
                        TextField("Name", text: $request.form.name)
                    }
                    Picker("Folder", selection: $request.form.folderId) {
                        Text("Top level").tag("")
                        ForEach(app.folderChoices, id: \.id) { folder in
                            Text(String(repeating: "    ", count: folder.depth) + folder.name).tag(folder.id)
                        }
                    }
                    FormField("Tags", help: "Separate tags with commas.", issue: issue("tags")) {
                        TextField("Tags", text: $request.form.tags)
                    }
                    if let connectionId = model.connectionId, let connection = app.connection(connectionId) {
                        LabeledContent {
                            Text(connection.name)
                        } label: {
                            HelpLabel("Connection", help: "The query also appears under this connection in the sidebar.")
                        }
                    }
                }
                if let problem = problem {
                    Section {
                        Label(problem, systemImage: "exclamationmark.triangle.fill")
                            .foregroundStyle(.red)
                    }
                }
            }
            .formStyle(.grouped)
            HStack {
                Spacer()
                Button("Cancel") { model.saving = nil }
                    .keyboardShortcut(.cancelAction)
                Button("Save") { submit() }
                    .keyboardShortcut(.defaultAction)
                    .disabled(saving)
            }
            .padding(16)
        }
        .frame(width: 440)
        .onChange(of: request.form.name) { forget("name") }
        .onChange(of: request.form.tags) { forget("tags") }
        .onChange(of: model.saving?.issues) { _, issues in
            request.issues = issues ?? []
        }
        .onChange(of: model.saving?.problem) { _, problem in
            request.problem = problem
        }
    }

    /// The SQL's own problem (too long, empty) or a failure, shown under the form.
    private var problem: String? {
        request.problem ?? request.issues.first { $0.field == "sql" }?.message
    }

    /// A field's problem goes away once the user changes the field; Save checks again.
    private func forget(_ field: String) {
        request.issues.removeAll { $0.field == field }
    }

    private func issue(_ field: String) -> String? {
        request.issues.first(where: { $0.field == field })?.message
    }

    private func submit() {
        saving = true
        Task {
            await model.submit(request, in: app)
            saving = false
        }
    }
}
