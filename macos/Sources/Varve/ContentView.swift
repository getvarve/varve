import SwiftUI
import VarveKit

struct ContentView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        NavigationSplitView {
            SidebarView()
                .navigationSplitViewColumnWidth(min: 200, ideal: 250, max: 360)
        } detail: {
            DetailView()
        }
        .sheet(item: $model.newFolder) { request in
            NewFolderSheet(request: request)
        }
        .sheet(item: $model.editor) { request in
            ConnectionEditorView(request: request)
        }
        .connectPrompts(model.prompter)
        .confirmationDialog(
            "Delete connection “\(model.deleting?.name ?? "")”?",
            isPresented: Binding(get: { model.deleting != nil }, set: { if !$0 { model.deleting = nil } }),
            presenting: model.deleting
        ) { connection in
            Button("Delete connection", role: .destructive) {
                Task { await model.delete(connection) }
            }
        } message: { _ in
            Text("The connection profile and its keychain entries on this device are removed. Saved queries attached to it stay in their folders. Open tabs of this connection close.")
        }
        .alert(item: $model.alert) { alert in
            Alert(title: Text(alert.title), message: Text(alert.message))
        }
    }
}

/// What the selected node shows.
private struct DetailView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        switch model.phase {
        case .starting:
            ProgressView()
                .controlSize(.small)
        case .failed(let message):
            ContentUnavailableView(
                "Varve could not start",
                systemImage: "exclamationmark.triangle",
                description: Text(message)
            )
        case .ready:
            if let object = model.selectedObject {
                ObjectDetail(node: object.node, engine: model.connection(object.node.connectionId)?.engine)
            } else if let key = model.selection, let node = model.node(for: key) {
                switch node {
                case .folder(_, let folder, let children):
                    FolderDetail(folder: folder, children: children)
                case .connection(_, let connection, let address, _):
                    ConnectionDetail(connection: connection, address: address)
                case .query(_, let query, _):
                    QueryDetail(query: query)
                }
            } else if model.isEmpty {
                ContentUnavailableView {
                    Label("No connections yet", systemImage: "cylinder.split.1x2")
                } description: {
                    Text("Connections and saved queries you create appear in the sidebar, in folders you choose.")
                } actions: {
                    Button("New connection…") { model.beginNewConnection() }
                }
            } else {
                ContentUnavailableView("Nothing selected", systemImage: "sidebar.left")
            }
        }
    }
}

/// An object node shows the overview of the schema (or MySQL database) it is in. A table's own
/// view comes with table data (phase 5) and the designers (phase 6); until then the pane keeps
/// showing where the object is. Server objects and tools have no overview yet.
private struct ObjectDetail: View {
    let node: ObjectNode
    let engine: Engine?

    var body: some View {
        if let target = OverviewTarget(node: node, engine: engine) {
            OverviewScreen(target: target)
        } else {
            ContentUnavailableView {
                Label(node.name, systemImage: node.symbol)
            }
        }
    }
}

/// A folder: what is in it, as a table.
private struct FolderDetail: View {
    @Environment(AppModel.self) private var model
    let folder: Folder
    let children: [TreeNode]

    var body: some View {
        Group {
            if children.isEmpty {
                ContentUnavailableView("This folder is empty", systemImage: "folder")
            } else {
                Table(children, selection: .constant(nil as String?)) {
                    TableColumn("Name") { node in
                        Label(node.name, systemImage: node.symbol)
                    }
                    TableColumn("Kind") { node in
                        Text(kind(of: node))
                            .foregroundStyle(.secondary)
                    }
                    TableColumn("Address") { node in
                        if case .connection(_, _, let address, _) = node {
                            Text(address)
                                .monospacedDigit()
                        }
                    }
                    TableColumn("Environment") { node in
                        if case .connection(_, let connection, _, _) = node {
                            Text(model.display?.environment(connection.environment)?.label ?? connection.environment.rawValue)
                        }
                    }
                }
                .contextMenu(forSelectionType: String.self) { _ in
                } primaryAction: { keys in
                    if let key = keys.first { model.selection = key }
                }
            }
        }
        .navigationTitle(folder.name)
    }

    private func kind(of node: TreeNode) -> String {
        switch node {
        case .folder: "Folder"
        case .connection(_, let connection, _, _): model.display?.engine(connection.engine)?.name ?? connection.engine.rawValue
        case .query: "Saved query"
        }
    }
}

/// A connection: its query editor, with its settings in a popover.
private struct ConnectionDetail: View {
    @Environment(AppModel.self) private var model
    let connection: ConnectionProfile
    let address: String
    @State private var showsInfo = false

    var body: some View {
        QueryEditorView(model: model.editor(forConnection: connection), title: connection.name)
            .id(connection.id)
            .toolbar {
                ToolbarItemGroup(placement: .navigation) {
                    Button("Connection info", systemImage: "info.circle") { showsInfo.toggle() }
                        .help("The connection's settings")
                        .popover(isPresented: $showsInfo, arrowEdge: .bottom) {
                            ConnectionInfo(connection: connection, address: address)
                        }
                    Button("Edit", systemImage: "pencil") { model.beginEdit(connection.id) }
                        .help("Edit the connection")
                    if model.session(of: connection.id) != nil {
                        Button("Disconnect", systemImage: "bolt.slash") {
                            Task { await model.disconnect(connection.id) }
                        }
                        .help("Close the connection's session")
                    } else {
                        Button("Connect", systemImage: "bolt") {
                            Task { await model.connect(connection) }
                        }
                        .help("Open a session on the server")
                        .disabled(model.connecting.contains(connection.id))
                    }
                }
            }
    }
}

/// A connection's settings and whether it is connected.
private struct ConnectionInfo: View {
    @Environment(AppModel.self) private var model
    let connection: ConnectionProfile
    let address: String

    var body: some View {
        Form {
            Section {
                LabeledContent("Status") {
                    if let session = model.session(of: connection.id) {
                        HStack(spacing: 6) {
                            Label("Connected", systemImage: "circle.fill")
                                .foregroundStyle(.green)
                            Text("\(model.display?.engine(session.server.engine)?.name ?? session.server.engine.rawValue) \(session.server.version)")
                                .monospaced()
                        }
                    } else if model.connecting.contains(connection.id) {
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.small)
                            Text("Connecting…")
                        }
                    } else {
                        Text("Not connected")
                            .foregroundStyle(.secondary)
                    }
                }
            }
            Section {
                LabeledContent("Engine", value: model.display?.engine(connection.engine)?.name ?? connection.engine.rawValue)
                LabeledContent("Address") {
                    Text(address)
                        .monospacedDigit()
                        .textSelection(.enabled)
                }
                if let database = connection.database {
                    LabeledContent(connection.engine == .postgres ? "Database" : "Default schema", value: database)
                }
                if let username = connection.username {
                    LabeledContent("User", value: username)
                }
            }
            Section {
                LabeledContent("Environment") {
                    EnvironmentTag(environment: connection.environment)
                }
                LabeledContent("Read-only", value: connection.options.readOnly ? "Yes" : "No")
                if connection.ssh.enabled {
                    LabeledContent("SSH tunnel", value: "\(connection.ssh.host):\(connection.ssh.port)")
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 380)
        .fixedSize(horizontal: false, vertical: true)
    }
}

/// A saved query, in its own editor.
private struct QueryDetail: View {
    @Environment(AppModel.self) private var model
    let query: SavedQuery

    var body: some View {
        QueryEditorView(model: model.editor(forQuery: query), title: query.name)
            .id(query.id)
    }
}

/// Asks for the name of a new folder.
private struct NewFolderSheet: View {
    @Environment(AppModel.self) private var model
    @State var request: NewFolder
    @State private var saving = false

    init(request: NewFolder) {
        _request = State(initialValue: request)
    }

    var body: some View {
        VStack(spacing: 0) {
            SheetTitle("New folder")
            form
        }
    }

    private var form: some View {
        Form {
            TextField("Name", text: $request.name)
            if let problem = model.newFolder?.problem {
                Text(problem)
                    .foregroundStyle(.red)
            }
        }
        .formStyle(.grouped)
        .frame(width: 360)
        .navigationTitle("New folder")
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Cancel") { model.newFolder = nil }
            }
            ToolbarItem(placement: .confirmationAction) {
                Button("Create") {
                    saving = true
                    Task {
                        await model.createFolder(request)
                        saving = false
                    }
                }
                .disabled(saving || request.name.trimmingCharacters(in: .whitespaces).isEmpty)
            }
        }
    }
}
