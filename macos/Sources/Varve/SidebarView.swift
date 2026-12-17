import SwiftUI
import VarveKit

/// The system sidebar: edge to edge, the system's selection, section headers and fold button.
/// Rows show SF Symbols in the sidebar's tint and plain counts; the footer is a plain row.
struct SidebarView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.appearsActive) private var appearsActive

    var body: some View {
        @Bindable var model = model
        List(selection: $model.selection) {
            if model.isReady {
                Section("Personal") {
                    if model.shownTree.isEmpty, !model.filter.isEmpty {
                        Text("Nothing matches “\(model.filter)”")
                            .foregroundStyle(.secondary)
                            .selectionDisabled()
                    }
                    OutlineGroup(model.shownTree, children: \.children) { node in
                        SidebarRow(node: node)
                            .tag(node.key)
                            .contextMenu { SidebarMenu(node: node) }
                    }
                }
            }
        }
        .listStyle(.sidebar)
        .searchable(text: $model.filter, placement: .sidebar, prompt: "Filter")
        .safeAreaInset(edge: .bottom) {
            // Looks like the rows above it: primary text and an icon in the sidebar's tint, both
            // dimmed like the rows while the window is in the background.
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
        }
    }
}

/// One row of the tree.
private struct SidebarRow: View {
    @Environment(AppModel.self) private var model
    let node: TreeNode

    var body: some View {
        switch node {
        case .folder(_, let folder, _):
            Label(folder.name, systemImage: node.symbol)
                .badge(connectionCount(in: node))
        case .connection(_, let connection, let address, _):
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
                Image(systemName: node.symbol)
            }
            .help("\(model.display?.engine(connection.engine)?.name ?? connection.engine.rawValue), \(address)")
        case .query(_, let query, _):
            Label(query.name, systemImage: node.symbol)
        }
    }

    /// The connections in a folder and its subfolders, as a plain count.
    private func connectionCount(in node: TreeNode) -> Int {
        (node.children ?? []).reduce(0) { total, child in
            switch child {
            case .folder: total + connectionCount(in: child)
            case .connection: total + 1
            case .query: total
            }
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

/// The actions of a row's context menu.
private struct SidebarMenu: View {
    @Environment(AppModel.self) private var model
    let node: TreeNode

    var body: some View {
        switch node {
        case .connection(_, let connection, _, _):
            if model.session(of: connection.id) != nil {
                Button("Disconnect") { Task { await model.disconnect(connection.id) } }
            } else {
                Button("Connect") { Task { await model.connect(connection) } }
                    .disabled(model.connecting.contains(connection.id))
            }
            Divider()
            Button("Edit…") { model.beginEdit(connection.id) }
            Button("Duplicate") { Task { await model.duplicate(connection.id) } }
            Divider()
            Button("Delete…", role: .destructive) { model.deleting = connection }
        case .folder:
            Button("New connection…") {
                model.selection = node.key
                model.beginNewConnection()
            }
            Button("New folder…") {
                model.selection = node.key
                model.beginNewFolder()
            }
        case .query:
            EmptyView()
        }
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
