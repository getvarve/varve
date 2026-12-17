import SwiftUI
import VarveKit

/// What an overview shows: the objects of a PostgreSQL schema, or of a MySQL or MariaDB
/// database. The core lists, filters and sorts; this keeps what the user chose and asks again.
@Observable
final class OverviewModel {
    enum Phase: Equatable {
        case preparing
        /// The user cancelled a connect prompt.
        case cancelled
        case failed(title: String, message: String)
        case ready
    }

    let connectionId: String
    /// The PostgreSQL database to show the schemas of; nil for the session's own, or for engines
    /// whose picker lists databases.
    let database: String?
    /// The entry to start on; nil for the default one.
    private let wanted: String?

    private(set) var phase = Phase.preparing
    private(set) var ready: OverviewReady?
    /// The schema or database in the picker.
    var choice: String? {
        didSet { if choice != oldValue, choice != nil { Task { await list() } } }
    }
    private(set) var view: OverviewView?
    /// The listing failed (the picker stays).
    private(set) var listError: (title: String, message: String)?
    private(set) var loading = false
    var search = "" {
        didSet { if search != oldValue { Task { await redraw() } } }
    }
    var kinds: Set<String> = [] {
        didSet { if kinds != oldValue { Task { await redraw() } } }
    }
    var sort = OverviewSort(column: .kind) {
        didSet { if sort != oldValue { Task { await redraw() } } }
    }

    @ObservationIgnored private var listing: UInt64?
    @ObservationIgnored private weak var app: AppModel?
    /// Each list counts, and each redraw; an answer to an older one is dropped.
    @ObservationIgnored private var listGeneration = 0
    @ObservationIgnored private var generation = 0

    init(connectionId: String, database: String?, choice: String?, app: AppModel) {
        self.connectionId = connectionId
        self.database = database
        self.wanted = choice
        self.app = app
    }

    /// Forgets the listing in the core when the view goes.
    func close() {
        if let listing {
            self.listing = nil
            Task { try? await Core.forgetOverview(listing) }
        }
    }

    /// Prepares (opening the session the overview needs) and lists the first entry.
    func start() async {
        phase = .preparing
        listError = nil
        guard let app, let session = await app.ensureSession(connectionId) else {
            phase = .cancelled
            return
        }
        var openedDatabase = false
        while true {
            let prepared: OverviewPrepared
            do {
                prepared = try await Core.prepareOverview(connectionId: connectionId, sessionId: session.id, database: database)
            } catch let error as VarveError where error.isLostSession {
                app.sessionLost(connectionId)
                phase = .failed(title: error.title, message: error.fullMessage)
                return
            } catch let error as VarveError {
                phase = .failed(title: error.title, message: error.fullMessage)
                return
            } catch {
                phase = .failed(title: "Could not read the objects", message: error.localizedDescription)
                return
            }
            switch prepared {
            case .needsSession(let database):
                // Once: a second ask means the browser stopped meanwhile.
                guard !openedDatabase, await app.openObjectSession(connectionId, database: database) else {
                    phase = .cancelled
                    return
                }
                openedDatabase = true
            case .ready(let ready):
                self.ready = ready
                phase = .ready
                let first = wanted.flatMap { name in ready.choices.first { $0.name == name }?.name } ?? ready.choice
                if choice == first, choice != nil {
                    await list()
                } else {
                    choice = first
                }
                return
            }
        }
    }

    /// Reads the objects of the picked entry again.
    func list() async {
        guard let app, let ready, let choice else { return }
        listGeneration += 1
        let mine = listGeneration
        loading = true
        defer { if mine == listGeneration { loading = false } }
        do {
            let id = try await Core.listOverview(
                connectionId: connectionId, sessionId: ready.sessionId, database: ready.database,
                choice: choice, replace: listing
            )
            guard mine == listGeneration else {
                try? await Core.forgetOverview(id)
                return
            }
            listing = id
            listError = nil
            await redraw()
        } catch let error as VarveError {
            guard mine == listGeneration else { return }
            if error.isLostSession {
                await app.objectSessionLost(connectionId, sessionId: ready.sessionId)
            }
            listError = (error.title, error.fullMessage)
            view = nil
        } catch {
            guard mine == listGeneration else { return }
            listError = ("Could not read the objects", error.localizedDescription)
            view = nil
        }
    }

    /// Refresh: prepares again when the session went, else lists again.
    func refresh() async {
        if case .ready = phase, listError == nil || ready == nil {
            await list()
        } else {
            await start()
        }
    }

    private func redraw() async {
        guard let listing else { return }
        generation += 1
        let mine = generation
        let filter = OverviewFilter(text: search, kinds: kinds)
        do {
            let next = try await Core.overviewView(connectionId: connectionId, id: listing, sort: sort, filter: filter)
            guard mine == generation else { return }
            view = next
        } catch {
            guard mine == generation else { return }
            listError = ("Could not show the objects", error.localizedDescription)
        }
    }

    func toggle(_ kind: String) {
        guard let view else { return }
        var next = view.kinds
        if next.contains(kind) { next.remove(kind) } else { next.insert(kind) }
        kinds = next
    }

    func showAll() {
        kinds = []
        search = ""
    }
}

/// The overview of where a node is, in the detail pane.
struct OverviewScreen: View {
    let target: OverviewTarget

    var body: some View {
        // A new model per target: the nodes of one schema share it.
        OverviewHost(target: target)
            .id(target)
    }
}

/// Which overview shows a node: a PostgreSQL schema (in its database), or a MySQL or MariaDB
/// database.
struct OverviewTarget: Hashable {
    var connectionId: String
    var database: String?
    var choice: String?

    /// Nil for nodes outside any database (server objects, tools, Redis).
    init?(node: ObjectNode, engine: Engine?) {
        guard let engine, engine != .redis, let place = node.placeDatabase else { return nil }
        connectionId = node.connectionId
        if engine == .postgres {
            database = place
            // A database, or a database-wide object: its default schema.
            choice = node.placeSchema
        } else {
            database = nil
            choice = place
        }
    }
}

private struct OverviewHost: View {
    @Environment(AppModel.self) private var app
    let target: OverviewTarget
    @State private var model: OverviewModel?

    var body: some View {
        Group {
            if let model {
                OverviewContent(model: model)
            } else {
                ProgressView().controlSize(.small)
            }
        }
        .task {
            let model = OverviewModel(
                connectionId: target.connectionId, database: target.database, choice: target.choice, app: app
            )
            self.model = model
            await model.start()
        }
        .onDisappear { model?.close() }
    }
}

private struct OverviewContent: View {
    @Environment(AppModel.self) private var app
    @Bindable var model: OverviewModel
    @State private var selection: Set<String> = []
    @State private var order: [KeyPathComparator<OverviewRow>] = [KeyPathComparator(\.kindLabel)]

    var body: some View {
        switch model.phase {
        case .preparing:
            ProgressView("Reading the objects…")
                .controlSize(.small)
        case .cancelled:
            ContentUnavailableView {
                Label("Not connected", systemImage: "bolt.horizontal.circle")
            } actions: {
                Button("Connect") { Task { await model.start() } }
            }
        case .failed(let title, let message):
            ContentUnavailableView {
                Label(title, systemImage: "exclamationmark.triangle")
            } description: {
                Text(message)
            } actions: {
                Button("Retry") { Task { await model.start() } }
            }
        case .ready:
            VStack(spacing: 0) {
                if let warning = model.ready?.capabilitiesError {
                    Label("Some objects may be missing: \(warning)", systemImage: "exclamationmark.triangle")
                        .font(.callout)
                        .foregroundStyle(.orange)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 6)
                }
                if let view = model.view, view.total > 0 {
                    // The count sits at the end of the chip row: in the toolbar it would get a
                    // glass capsule of its own.
                    HStack(spacing: 8) {
                        chips(view)
                        Text(countText(view))
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                            .fixedSize()
                            .padding(.trailing, 12)
                    }
                }
                listing
            }
            .toolbar { toolbar }
            .navigationTitle(app.connection(model.connectionId)?.name ?? "Overview")
            .searchable(text: $model.search, placement: .toolbar, prompt: "Search objects")
        }
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .navigation) {
            if let ready = model.ready {
                Picker(ready.pickerLabel, selection: $model.choice) {
                    ForEach(ready.choices) { choice in
                        Text(choice.name).tag(Optional(choice.name))
                    }
                }
                .help(ready.pickerLabel)
                .fixedSize()
            }
        }
        ToolbarItem(placement: .primaryAction) {
            Button("Refresh", systemImage: "arrow.clockwise") { Task { await model.refresh() } }
                .disabled(model.loading)
                .keyboardShortcut("r")
        }
    }

    private func countText(_ view: OverviewView) -> String {
        let total = view.total == 1 ? "1 object" : "\(view.total.formatted()) objects"
        return view.rows.count == view.total ? total : "\(view.rows.count.formatted()) of \(total)"
    }

    private func chips(_ view: OverviewView) -> some View {
        ScrollView(.horizontal) {
            HStack(spacing: 6) {
                ForEach(view.chips) { chip in
                    Toggle(isOn: Binding(get: { view.kinds.contains(chip.kind) }, set: { _ in model.toggle(chip.kind) })) {
                        Text("\(chip.label) \(chip.count.formatted())")
                            .monospacedDigit()
                    }
                    .toggleStyle(.button)
                    .controlSize(.small)
                }
                if !view.kinds.isEmpty || !model.search.isEmpty {
                    Button("Show all") { model.showAll() }
                        .controlSize(.small)
                        .buttonStyle(.link)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
        }
        .scrollIndicators(.never)
    }

    @ViewBuilder
    private var listing: some View {
        if let error = model.listError {
            ContentUnavailableView {
                Label(error.title, systemImage: "exclamationmark.triangle")
            } description: {
                Text(error.message)
            } actions: {
                Button("Retry") { Task { await model.refresh() } }
            }
        } else if let view = model.view {
            if view.total == 0 {
                ContentUnavailableView("No objects here.", systemImage: "tray")
            } else if view.rows.isEmpty {
                ContentUnavailableView {
                    Label("Nothing matches the search or the kind filter.", systemImage: "line.3.horizontal.decrease.circle")
                } actions: {
                    Button("Show all") { model.showAll() }
                }
            } else {
                table(view)
            }
        } else {
            ProgressView().controlSize(.small)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func table(_ view: OverviewView) -> some View {
        Table(view.rows, selection: $selection, sortOrder: $order) {
            TableColumn("Name", value: \.name) { row in
                Label {
                    Text(row.name).lineLimit(1)
                } icon: {
                    Image(systemName: ObjectNode.symbol(of: row.kind))
                        .foregroundStyle(.tint)
                }
                .help(row.name)
            }
            .width(min: 140, ideal: 240)
            TableColumn("Kind", value: \.kindLabel)
                .width(min: 80, ideal: 120)
            TableColumn("Rows (est.)", value: \.rowsForSort) { row in
                Text(row.rows.map { ObjectFigures.rows($0) } ?? "")
                    .monospacedDigit()
                    .frame(maxWidth: .infinity, alignment: .trailing)
            }
            .width(min: 70, ideal: 100)
            TableColumn("Size", value: \.sizeForSort) { row in
                Text(row.size.map { ObjectFigures.bytes($0) } ?? "")
                    .monospacedDigit()
                    .frame(maxWidth: .infinity, alignment: .trailing)
            }
            .width(min: 60, ideal: 90)
            TableColumn("Comment", value: \.commentForSort) { row in
                Text(row.comment ?? "")
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .help(row.comment ?? "")
            }
        }
        .onChange(of: order) { _, order in
            // The core sorts: the table's arrows only say what was asked.
            guard let first = order.first, let column = OverviewRow.column(of: first) else { return }
            if column == model.sort.column {
                model.sort = OverviewSort(column: column, descending: first.order == .reverse)
            } else {
                // A new column: rows and size start with the largest.
                let sort = OverviewSort(column: column, descending: column == .rows || column == .size)
                model.sort = sort
                self.order = [Self.comparator(sort)]
            }
        }
        .contextMenu(forSelectionType: String.self) { keys in
            if let key = keys.first, let index = view.rows.firstIndex(where: { $0.key == key }) {
                rowMenu(view, index)
            }
        } primaryAction: { keys in
            guard let key = keys.first, let index = view.rows.firstIndex(where: { $0.key == key }),
                  let action = view.menus[index].defaultAction else { return }
            run(action, view.nodes[index])
        }
        .onAppear { order = [Self.comparator(model.sort)] }
    }

    @ViewBuilder
    private func rowMenu(_ view: OverviewView, _ index: Int) -> some View {
        ForEach(view.menus[index].items) { entry in
            if entry.separatorBefore {
                Divider()
            }
            Button(entry.label) { run(entry.id, view.nodes[index]) }
        }
    }

    private func run(_ action: ObjectAction, _ node: ObjectNode) {
        // A row's refresh reads the listing again: its nodes are not in the tree.
        if action == .refresh {
            Task { await model.list() }
        } else {
            app.runObjectAction(action, on: node)
        }
    }

    private static func comparator(_ sort: OverviewSort) -> KeyPathComparator<OverviewRow> {
        let order: SortOrder = sort.descending ? .reverse : .forward
        return switch sort.column {
        case .name: KeyPathComparator(\.name, order: order)
        case .kind: KeyPathComparator(\.kindLabel, order: order)
        case .rows: KeyPathComparator(\.rowsForSort, order: order)
        case .size: KeyPathComparator(\.sizeForSort, order: order)
        case .comment: KeyPathComparator(\.commentForSort, order: order)
        }
    }
}

private extension OverviewRow {
    nonisolated var rowsForSort: UInt64 { rows ?? 0 }
    nonisolated var sizeForSort: UInt64 { size ?? 0 }
    nonisolated var commentForSort: String { comment ?? "" }

    static func column(of comparator: KeyPathComparator<OverviewRow>) -> OverviewColumn? {
        switch comparator.keyPath {
        case \OverviewRow.name: .name
        case \OverviewRow.kindLabel: .kind
        case \OverviewRow.rowsForSort: .rows
        case \OverviewRow.sizeForSort: .size
        case \OverviewRow.commentForSort: .comment
        default: nil
        }
    }
}
