import SwiftUI
import VarveKit

/// The system sidebar: edge to edge, the system's selection, section headers and fold button.
/// Rows show SF Symbols in the sidebar's tint and plain counts; the footer is a plain row. The
/// rows come from the core (folders, connections, saved queries and the connections' objects);
/// this view draws them and opens and closes them.
struct SidebarView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.appearsActive) private var appearsActive

    var body: some View {
        @Bindable var model = model
        List(selection: $model.selection) {
            if model.isReady {
                Section("Personal") {
                    if model.sidebar.isEmpty, !model.filterText.isEmpty {
                        Text("Nothing matches “\(model.filter)”")
                            .foregroundStyle(.secondary)
                            .selectionDisabled()
                    }
                    ForEach(model.sidebar) { item in
                        SidebarNode(item: item)
                    }
                }
            }
        }
        .listStyle(.sidebar)
        .contextMenu(forSelectionType: String.self) { keys in
            if let key = keys.first, let item = model.sidebarItem(key) {
                SidebarMenu(item: item)
            }
        } primaryAction: { keys in
            if let key = keys.first, let item = model.sidebarItem(key) {
                activate(item)
            }
        }
        .searchable(text: $model.filter, placement: .sidebar, prompt: "Filter")
        .safeAreaBar(edge: .bottom) {
            // Looks like the rows above it: primary text and an icon in the sidebar's tint, both
            // dimmed like the rows while the window is in the background. A bar, so rows that
            // scroll under it fade out instead of running through it.
            Button { model.beginNewFolder() } label: {
                Label {
                    Text("New folder")
                        .foregroundStyle(appearsActive ? .primary : .secondary)
                } icon: {
                    Image(systemName: "folder.badge.plus")
                        .foregroundStyle(appearsActive ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .disabled(!model.isReady)
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
            // The sidebar's own ground under a hairline, as the rows above it stand on.
            .background(SidebarGround())
            .overlay(alignment: .top) { Divider() }
        }
    }

    /// Return or a double click: an object runs its default action unless the row opens
    /// instead; folders, connections and groups open or close.
    private func activate(_ item: SidebarItem) {
        switch item.kind {
        case .object(let node, let menu):
            if !menu.doubleClickExpands, let action = menu.defaultAction {
                model.runObjectAction(action, on: node)
            } else {
                model.setExpanded(item, !item.expanded)
            }
        case .folder, .connection:
            model.setExpanded(item, !item.expanded)
        case .query, .status:
            break
        }
    }
}

/// A row and, when it is open, the rows under it.
private struct SidebarNode: View {
    @Environment(AppModel.self) private var model
    let item: SidebarItem

    var body: some View {
        if item.expandable {
            DisclosureGroup(isExpanded: Binding(get: { item.expanded }, set: { model.setExpanded(item, $0) })) {
                ForEach(item.children) { child in
                    SidebarNode(item: child)
                }
            } label: {
                SidebarRow(item: item)
            }
            .tag(item.key)
        } else if case .status = item.kind {
            SidebarRow(item: item)
                .selectionDisabled()
        } else {
            SidebarRow(item: item)
                .tag(item.key)
        }
    }
}

/// One row of the tree.
private struct SidebarRow: View {
    @Environment(AppModel.self) private var model
    let item: SidebarItem

    var body: some View {
        switch item.kind {
        case .folder(let folder, let connections):
            Label(folder.name, systemImage: "folder")
                .badge(connections)
        case .connection(let connection, let address):
            Label {
                HStack(spacing: 5) {
                    Text(connection.name)
                    if model.session(of: connection.id) != nil {
                        ConnectedDot()
                    }
                    Spacer(minLength: 6)
                    EnvironmentWord(environment: connection.environment)
                }
            } icon: {
                Image(systemName: connection.engine == .redis ? "square.stack.3d.up" : "cylinder")
            }
            .help("\(model.display?.engine(connection.engine)?.name ?? connection.engine.rawValue), \(address)")
        case .query(let query, _):
            Label(query.name, systemImage: "doc.text")
        case .object(let node, _):
            ObjectRow(node: node)
        case .status(let owner, let connectionId, let state, _):
            StatusRow(ownerKey: owner, connectionId: connectionId, state: state)
        }
    }
}

/// A node of a connection's objects: its name, a group's count, and its hint (the catalog's
/// short detail with figures in the system's format, then its flags).
private struct ObjectRow: View {
    let node: ObjectNode

    var body: some View {
        Label {
            HStack(spacing: 5) {
                // The name keeps its room; the detail at the end gives way first.
                Text(node.name)
                    .lineLimit(1)
                    .layoutPriority(1)
                if let count = node.count, node.type == .group {
                    Text("(\(count.formatted()))")
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                }
                Spacer(minLength: 6)
                if node.type == .redisDb, let keys = node.keys, let count = UInt64(keys) {
                    Text("\(ObjectFigures.rows(count)) keys")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .monospacedDigit()
                } else if let hint = node.hint() {
                    // Cut in the middle: the end holds the flags (`not null`).
                    Text(hint)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(hint)
                }
            }
        } icon: {
            Image(systemName: node.symbol)
        }
        .help(node.comment ?? "")
    }
}

/// Stands for children that are not there: not browsed yet, loading, nothing, or a failure with
/// the button that fixes it.
private struct StatusRow: View {
    @Environment(AppModel.self) private var model
    let ownerKey: String
    let connectionId: String
    let state: ObjectStatus

    var body: some View {
        HStack(spacing: 6) {
            switch state {
            case .idle:
                Text("Browse objects")
                    .foregroundStyle(.secondary)
                Spacer(minLength: 6)
                Button("Connect") { Task { await model.browse(connectionId) } }
                    .controlSize(.small)
            case .loading(let message):
                ProgressView()
                    .controlSize(.mini)
                Text(message)
                    .foregroundStyle(.secondary)
            case .empty:
                Text("Nothing here")
                    .foregroundStyle(.secondary)
            case .error(let title, let message, let reconnect):
                Label("\(title): \(message)", systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.red)
                    .lineLimit(2)
                    .help("\(title): \(message)")
                Spacer(minLength: 6)
                Button(reconnect ? "Reconnect" : "Retry") {
                    let root = ownerKey == "objects:\(connectionId)"
                    Task { await model.retryObjects(connectionId, key: root ? nil : ownerKey) }
                }
                .controlSize(.small)
            }
        }
        .font(.callout)
    }
}

/// The actions of a row's context menu.
private struct SidebarMenu: View {
    @Environment(AppModel.self) private var model
    let item: SidebarItem

    var body: some View {
        switch item.kind {
        case .connection(let connection, _):
            if model.session(of: connection.id) != nil {
                Button("Disconnect") { Task { await model.disconnect(connection.id) } }
            } else {
                Button("Connect") { Task { await model.connect(connection) } }
                    .disabled(model.connecting.contains(connection.id))
            }
            if connection.engine != .redis {
                Divider()
                Button("Open overview") { Task { await model.openOverview(connection) } }
            }
            Divider()
            if model.isBrowsing(connection.id) {
                Button("Refresh objects") { Task { await model.refreshObjects(connection.id, key: nil) } }
                if connection.engine != .redis {
                    let shown = model.includesSystemObjects(connection)
                    Button(shown ? "Hide system objects" : "Show system objects") {
                        Task { await model.setIncludeSystemObjects(connection.id, !shown) }
                    }
                }
                Button("Close object browser") { Task { await model.stopBrowsing(connection.id) } }
            } else {
                Button("Browse objects") { model.setExpanded(item, true) }
            }
            Divider()
            Button("Edit…") { model.beginEdit(connection.id) }
            Button("Duplicate") { Task { await model.duplicate(connection.id) } }
            Divider()
            Button("Delete…", role: .destructive) { model.deleting = connection }
        case .folder:
            Button("New connection…") {
                model.selection = item.key
                model.beginNewConnection()
            }
            Button("New folder…") {
                model.selection = item.key
                model.beginNewFolder()
            }
        case .object(let node, let menu):
            ObjectMenuItems(node: node, menu: menu)
        case .query, .status:
            EmptyView()
        }
    }
}

/// The entries of an object node's menu, as the core lists them.
struct ObjectMenuItems: View {
    @Environment(AppModel.self) private var model
    let node: ObjectNode
    let menu: ObjectMenu

    var body: some View {
        ForEach(menu.items) { entry in
            if entry.separatorBefore {
                Divider()
            }
            Button(entry.label) { model.runObjectAction(entry.id, on: node) }
        }
    }
}

/// The dot after the name of a connected connection: green, and on the selected row in the
/// selection's text colour, where green would vanish on the accent.
private struct ConnectedDot: View {
    @Environment(\.backgroundProminence) private var prominence

    var body: some View {
        Circle()
            .fill(prominence == .increased ? AnyShapeStyle(.primary) : AnyShapeStyle(.green))
            .frame(width: 6, height: 6)
            .accessibilityLabel("Connected")
    }
}

/// The environment's short word at the end of a connection's row, in its own colour; on the
/// selected row in the selection's text colour, as the system draws secondary text there.
private struct EnvironmentWord: View {
    @Environment(AppModel.self) private var model
    @Environment(\.backgroundProminence) private var prominence
    let environment: ConnectionEnvironment

    var body: some View {
        Text(model.display?.environment(environment)?.tag ?? environment.rawValue.capitalized)
            .font(.caption)
            .foregroundStyle(prominence == .increased ? AnyShapeStyle(.secondary) : AnyShapeStyle(environment.tint))
    }
}


/// The environment's word in its own color, for the detail pane.
struct EnvironmentTag: View {
    @Environment(AppModel.self) private var model
    /// Increased on a selected row: the label then takes the selection's text colour.
    @Environment(\.backgroundProminence) private var prominence
    let environment: ConnectionEnvironment

    var body: some View {
        Text(model.display?.environment(environment)?.label ?? environment.rawValue)
            .foregroundStyle(prominence == .increased ? AnyShapeStyle(.secondary) : AnyShapeStyle(environment.tint))
            .help(model.display?.environment(environment)?.help ?? "")
    }
}

extension ConnectionEnvironment {
    /// The color the Tauri app uses for the environment: green, blue, amber, red.
    var tint: Color {
        switch self {
        case .development: .green
        case .test: .blue
        case .staging: .orange
        case .production: .red
        }
    }
}

extension TreeNode {
    /// The SF Symbol of the node.
    var symbol: String {
        switch self {
        case .folder: "folder"
        case .connection(_, let connection, _, _):
            connection.engine == .redis ? "square.stack.3d.up" : "cylinder"
        case .query: "doc.text"
        }
    }
}

extension ObjectNode {
    /// The SF Symbol of the node, by what it is.
    var symbol: String {
        switch type {
        case .database, .redisDb: "cylinder"
        case .schema: "square.grid.3x3"
        case .group: "folder"
        case .section: "server.rack"
        case .panel: "waveform.path.ecg"
        case .action:
            switch action {
            case "keys": "key"
            case "console": "terminal"
            case "notify": "bell"
            case "pubsub": "dot.radiowaves.left.and.right"
            default: "wrench.and.screwdriver"
            }
        case .object: Self.symbol(of: objectKind ?? "")
        }
    }

    /// The SF Symbol of an object kind (`table`, `materializedView`).
    static func symbol(of kind: String) -> String {
        switch kind {
        case "database": "cylinder"
        case "schema": "square.grid.3x3"
        case "table": "tablecells"
        case "partitionedTable", "partition": "rectangle.split.3x1"
        case "view": "eye"
        case "materializedView": "square.stack.3d.down.right"
        case "column": "rectangle.split.1x2"
        case "index": "list.bullet.indent"
        case "constraint": "lock"
        case "sequence": "number"
        case "function", "procedure", "aggregate": "function"
        case "trigger", "eventTrigger": "bolt"
        case "enumType", "compositeType", "domain", "rangeType", "collation": "textformat"
        case "extension": "puzzlepiece.extension"
        case "rule": "arrow.triangle.branch"
        case "policy": "checkmark.shield"
        case "publication", "subscription": "dot.radiowaves.left.and.right"
        case "foreignDataWrapper", "foreignServer", "foreignTable": "link"
        case "tablespace": "externaldrive"
        case "cast", "operator": "plus.forwardslash.minus"
        case "event": "calendar.badge.clock"
        case "package", "packageBody": "shippingbox"
        default: "doc"
        }
    }
}

/// The material the sidebar itself is drawn on, for a bar that sits on the sidebar's ground.
private struct SidebarGround: NSViewRepresentable {
    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.material = .sidebar
        view.blendingMode = .behindWindow
        view.state = .followsWindowActiveState
        return view
    }

    func updateNSView(_ view: NSVisualEffectView, context: Context) {}
}
