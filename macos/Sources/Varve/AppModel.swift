import Foundation
import Observation
import VarveKit

/// The app's state: the core, the sidebar tree and what is selected.
@Observable
final class AppModel {
    enum Phase: Equatable {
        case starting
        case ready
        case failed(String)
    }

    private(set) var phase: Phase = .starting
    /// The whole tree, as the core built it.
    private(set) var tree: [TreeNode] = []
    /// What the sidebar shows: the tree with the connections' objects, filtered by ``filter``.
    var sidebar: [SidebarItem] = []
    private(set) var display: DisplayInfo?
    private(set) var info: AppInfo?
    /// The key of the selected row.
    var selection: String? {
        didSet { if selection != oldValue { noteSelectedObject() } }
    }
    /// The object node of the selected row, kept while the row is out of view (filtered, or
    /// its parent closed), so the detail pane keeps showing it.
    var selectedObject: SelectedObject?
    /// The sidebar's filter text.
    var filter = "" {
        didSet { if filter != oldValue { scheduleSidebarReload() } }
    }
    /// Open folders and connections, and open object nodes; kept across runs.
    var expanded: Set<String> = []
    var objectExpanded: Set<String> = []
    /// Object nodes in the order they were opened, to keep the most recent when there are many.
    @ObservationIgnored var objectExpandedOrder: [String] = []
    /// What the object browser says of each connection (browsing, system objects shown).
    var objectStates: [String: ObjectsState] = [:]
    /// Sessions the object browser holds on other PostgreSQL databases, with their connection.
    /// Not in ``sessions``: those are the connections' own.
    @ObservationIgnored var browserSessions: [String: String] = [:]
    /// Session opens on their way, by connection and database, so two loads that need the same
    /// session wait for one open.
    @ObservationIgnored var sessionOpens: [String: Task<Bool, Never>] = [:]
    /// Object nodes whose children are being asked for.
    @ObservationIgnored var expanding: Set<String> = []
    @ObservationIgnored var sidebarGeneration = 0
    @ObservationIgnored var sidebarReload: Task<Void, Never>?
    /// The name of a folder being created, while the sheet asks for it.
    var newFolder: NewFolder?
    /// The connection editor, while it is open.
    var editor: EditorRequest?
    /// A connection waiting for the user to confirm its deletion.
    var deleting: ConnectionProfile?
    /// A failure to show.
    var alert: AlertMessage?
    /// The open sessions of the window.
    var sessions: [SessionInfo] = []
    /// Connections being connected right now.
    private(set) var connecting: Set<String> = []
    /// Shows the prompts of connects started from the sidebar and the detail pane.
    let prompter = ConnectPrompter()
    /// The query editors, by what they belong to. Not observed: views ask for an editor while
    /// they draw, and the editor itself is observable.
    @ObservationIgnored private var editors: [String: QueryEditorModel] = [:]

    var isReady: Bool { phase == .ready }

    var isEmpty: Bool { tree.isEmpty }

    /// Starts the core and loads the tree. Called once, when the window appears.
    func start() async {
        guard phase == .starting else { return }
        let environment = ProcessInfo.processInfo.environment
        // A development build never opens the installed Varve's app.db.
        if Bundle.main.object(forInfoDictionaryKey: "VarveDevelopmentBuild") as? Bool == true,
            environment["VARVE_DATA_DIR"] == nil
        {
            phase = .failed("This development build needs VARVE_DATA_DIR, so it never opens the data of the installed Varve.")
            return
        }
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0.0.0"
        do {
            try await Core.start(
                appVersion: version,
                dataDirectory: environment["VARVE_DATA_DIR"].map { URL(filePath: $0) },
                memorySecrets: environment["VARVE_SECRETS"] == "memory"
            )
            async let display = Core.displayInfo()
            async let info = Core.appInfo()
            self.display = try await display
            self.info = try await info
            restoreExpanded()
            phase = .ready
            await reload()
            await reloadSessions()
            listenForChanges()
        } catch {
            phase = .failed(error.localizedDescription)
        }
    }

    /// Loads the tree again.
    func reload() async {
        do {
            tree = try await Core.workspaceTree()
            await reloadSidebar()
            refreshQueryEditors()
            if let selection, !isShown(selection) {
                self.selection = nil
            }
        } catch {
            alert = AlertMessage(title: "Could not load the connections", message: error.localizedDescription)
        }
    }

    /// The folders as the editor's folder menu lists them: depth first, with their depth.
    var folderChoices: [(id: String, name: String, depth: Int)] {
        var out: [(id: String, name: String, depth: Int)] = []
        func walk(_ nodes: [TreeNode], depth: Int) {
            for node in nodes {
                guard case .folder(_, let folder, let children) = node else { continue }
                out.append((folder.id, folder.name, depth))
                walk(children, depth: depth + 1)
            }
        }
        walk(tree, depth: 0)
        return out
    }

    /// The open session of `connectionId`, if there is one.
    func session(of connectionId: String) -> SessionInfo? {
        sessions.first { $0.connectionId == connectionId }
    }

    func beginNewConnection() {
        editor = EditorRequest(connectionId: nil, folderId: selectedFolderId, engine: nil)
    }

    func beginEdit(_ connectionId: String) {
        editor = EditorRequest(connectionId: connectionId)
    }

    /// Opens a session on `connection`, asking for what the keychain does not have.
    func connect(_ connection: ConnectionProfile) async {
        guard !connecting.contains(connection.id), session(of: connection.id) == nil else { return }
        connecting.insert(connection.id)
        defer { connecting.remove(connection.id) }
        do {
            let step = try await prompter.drive(try await Core.connect(connection.id))
            if case .connected(let session, let warnings) = step {
                sessions.append(session)
                if !warnings.isEmpty {
                    alert = AlertMessage(title: "Connected to \(connection.name)", message: warnings.joined(separator: "\n\n"))
                }
            }
        } catch let error as VarveError {
            alert = AlertMessage(title: error.title, message: error.fullMessage)
        } catch {
            alert = AlertMessage(title: "Could not connect", message: error.localizedDescription)
        }
    }

    /// Every connection, in tree order.
    var connections: [ConnectionProfile] {
        var out: [ConnectionProfile] = []
        func walk(_ nodes: [TreeNode]) {
            for node in nodes {
                if case .connection(_, let connection, _, _) = node { out.append(connection) }
                walk(node.children ?? [])
            }
        }
        walk(tree)
        return out
    }

    /// The connection with `id`, anywhere in the tree.
    func connection(_ id: String) -> ConnectionProfile? {
        guard case .connection(_, let connection, _, _) = node(for: "connection:\(id)") else { return nil }
        return connection
    }

    /// The session of `connectionId`, connecting first when there is none. Nil when the user
    /// declined a prompt or the connect failed (the failure is shown).
    func ensureSession(_ connectionId: String) async -> SessionInfo? {
        if let session = session(of: connectionId) { return session }
        guard let connection = connection(connectionId) else {
            alert = AlertMessage(title: "Could not connect", message: "The connection no longer exists.")
            return nil
        }
        await connect(connection)
        return session(of: connectionId)
    }

    /// Forgets a session the core says is gone, so the next run connects again.
    func sessionLost(_ connectionId: String) {
        for session in sessions where session.connectionId == connectionId {
            Task { try? await Core.objectSessionGone(connectionId: connectionId, sessionId: session.id) }
        }
        sessions.removeAll { $0.connectionId == connectionId }
    }

    /// The scratch editor of a connection.
    func editor(forConnection connection: ConnectionProfile) -> QueryEditorModel {
        let key = "connection:\(connection.id)"
        if let editor = editors[key] { return editor }
        let editor = QueryEditorModel(key: key, connectionId: connection.id)
        editors[key] = editor
        return editor
    }

    /// The editor of a saved query; it runs on the query's connection.
    func editor(forQuery query: SavedQuery) -> QueryEditorModel {
        let key = "query:\(query.id)"
        if let editor = editors[key] { return editor }
        let editor = QueryEditorModel(key: key, connectionId: query.connectionId, savedQuery: query)
        editors[key] = editor
        return editor
    }

    /// Moves an editor that saved a new query to that query: the sidebar opens it there, and
    /// its connection gets a fresh scratch editor.
    func adopt(_ editor: QueryEditorModel, as query: SavedQuery) {
        editors[editor.key] = nil
        editor.key = "query:\(query.id)"
        editors[editor.key] = editor
        selection = savedQueryNodeKey(query.id) ?? selection
    }

    /// The sidebar key of a saved query: under its connection when attached, else in its folder.
    private func savedQueryNodeKey(_ id: String) -> String? {
        savedQuery(id).map { _ in
            node(for: "query:\(id)") != nil ? "query:\(id)" : allQueryKeys(id).first ?? "query:\(id)"
        }
    }

    private func allQueryKeys(_ id: String) -> [String] {
        var keys: [String] = []
        func walk(_ nodes: [TreeNode]) {
            for node in nodes {
                if case .query(let key, let query, _) = node, query.id == id { keys.append(key) }
                walk(node.children ?? [])
            }
        }
        walk(tree)
        return keys
    }

    /// The saved query with `id`, anywhere in the tree.
    func savedQuery(_ id: String) -> SavedQuery? {
        func find(_ nodes: [TreeNode]) -> SavedQuery? {
            for node in nodes {
                if case .query(_, let query, _) = node, query.id == id { return query }
                if let hit = find(node.children ?? []) { return hit }
            }
            return nil
        }
        return find(tree)
    }

    /// Gives the editors of saved queries the stored query, and closes those whose query is gone.
    private func refreshQueryEditors() {
        for (key, editor) in editors {
            guard let id = editor.savedQuery?.id, key.hasPrefix("query:") else { continue }
            if let query = savedQuery(id) {
                editor.refresh(from: query)
            } else {
                editor.close()
                editors[key] = nil
            }
        }
    }

    /// Closes the editors of a connection or a saved query that is gone.
    private func closeEditors(where gone: (QueryEditorModel) -> Bool) {
        for (key, editor) in editors where gone(editor) {
            editor.close()
            editors[key] = nil
        }
    }

    /// Closes the session of `connectionId`, and stops browsing its objects.
    func disconnect(_ connectionId: String) async {
        await stopBrowsing(connectionId)
        guard let session = session(of: connectionId) else { return }
        do {
            try await Core.closeSession(session.id)
        } catch let error as VarveError where error.kind == .session {
            // Already closed on the core's side.
        } catch {
            alert = AlertMessage(title: "Could not disconnect", message: error.localizedDescription)
            return
        }
        sessions.removeAll { $0.id == session.id }
    }

    func duplicate(_ connectionId: String) async {
        do {
            let copy = try await Core.duplicateConnection(connectionId)
            await reload()
            selection = "connection:\(copy.id)"
        } catch {
            alert = AlertMessage(title: "Could not duplicate the connection", message: error.localizedDescription)
        }
    }

    /// Deletes the connection the user confirmed; its sessions close with it.
    func delete(_ connection: ConnectionProfile) async {
        deleting = nil
        do {
            await stopBrowsing(connection.id)
            try await Core.deleteConnection(connection.id)
            sessions.removeAll { $0.connectionId == connection.id }
            closeEditors { $0.key == "connection:\(connection.id)" }
            await reload()
        } catch {
            alert = AlertMessage(title: "Could not delete the connection", message: error.localizedDescription)
        }
    }

    /// Reads the open sessions from the core again.
    func reloadSessions() async {
        // The object browser's sessions on other databases are not the connections' own.
        if let open = try? await Core.sessions() {
            sessions = open.filter { browserSessions[$0.id] == nil }
        }
    }

    /// The node with `key`, anywhere in the tree.
    func node(for key: String) -> TreeNode? {
        func find(_ nodes: [TreeNode]) -> TreeNode? {
            for node in nodes {
                if node.key == key { return node }
                if let hit = find(node.children ?? []) { return hit }
            }
            return nil
        }
        return find(tree)
    }

    func beginNewFolder() {
        newFolder = NewFolder(parentId: selectedFolderId)
    }

    /// Creates the folder the sheet asked for, inside the selected folder if there is one.
    func createFolder(_ request: NewFolder) async {
        do {
            let folder: Folder = try await Core.call("create_folder", CreateFolder(parentId: request.parentId, name: request.name, color: nil))
            newFolder = nil
            await reload()
            selection = "folder:\(folder.id)"
        } catch let error as VarveError where error.kind == .invalid {
            newFolder?.problem = error.message
        } catch {
            newFolder = nil
            alert = AlertMessage(title: "Could not create the folder", message: error.localizedDescription)
        }
    }

    private var selectedFolderId: String? {
        guard let selection, case .folder(_, let folder, _) = node(for: selection) else { return nil }
        return folder.id
    }

    private func listenForChanges() {
        Task { [weak self] in
            for await event in Core.events() {
                switch event.name {
                case CoreEvent.recordsChanged:
                    await self?.reload()
                case CoreEvent.objectsChanged:
                    self?.scheduleSidebarReload()
                default:
                    break
                }
            }
        }
    }
}

struct NewFolder: Identifiable {
    let id = UUID()
    var parentId: String?
    var name = ""
    /// The core's reason for refusing the name.
    var problem: String?
}

struct AlertMessage: Identifiable {
    let id = UUID()
    var title: String
    var message: String
}

private nonisolated struct CreateFolder: Encodable, Sendable {
    var parentId: String?
    var name: String
    var color: String?
}
