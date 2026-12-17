import AppKit
import Foundation
import VarveKit

/// The selected object node with its row's menu.
struct SelectedObject: Equatable {
    var node: ObjectNode
    var menu: ObjectMenu
}

/// The sidebar and the object browser: what is open, loading what an open row needs, and the
/// sessions the browser asks for. The trees themselves live in the core; this draws them and
/// answers its steps.
extension AppModel {
    private static let expandedKey = "sidebar.expanded"
    private static let objectExpandedKey = "sidebar.objectExpanded"
    /// Open object nodes kept across runs; the most recently opened stay.
    private static let objectExpandedLimit = 2000

    // MARK: Open rows

    /// Reads the open rows of the last run.
    func restoreExpanded() {
        let defaults = UserDefaults.standard
        expanded = Set(defaults.stringArray(forKey: Self.expandedKey) ?? [])
        objectExpandedOrder = defaults.stringArray(forKey: Self.objectExpandedKey) ?? []
        objectExpanded = Set(objectExpandedOrder)
    }

    private func saveExpanded() {
        let defaults = UserDefaults.standard
        defaults.set(expanded.sorted(), forKey: Self.expandedKey)
        objectExpandedOrder.removeAll { !objectExpanded.contains($0) }
        if objectExpandedOrder.count > Self.objectExpandedLimit {
            let dropped = objectExpandedOrder.prefix(objectExpandedOrder.count - Self.objectExpandedLimit)
            objectExpanded.subtract(dropped)
            objectExpandedOrder.removeFirst(dropped.count)
        }
        defaults.set(objectExpandedOrder, forKey: Self.objectExpandedKey)
    }

    /// Opens or closes a row. Closing closes everything open under it too, so opening it again
    /// shows only its children. Opening a connection starts browsing its objects.
    func setExpanded(_ item: SidebarItem, _ open: Bool) {
        guard item.expandable, open != item.expanded else { return }
        switch item.kind {
        case .folder, .connection:
            // While filtering, folders and connections show open whatever is stored.
            guard filterText.isEmpty else { return }
            if open {
                expanded.insert(item.key)
                saveExpanded()
                if case .connection(let connection, _) = item.kind, !isBrowsing(connection.id) {
                    Task { await browse(connection.id) }
                }
                scheduleSidebarReload()
            } else {
                Task { await collapse(item.key) }
            }
        case .object:
            if open {
                objectExpanded.insert(item.key)
                objectExpandedOrder.append(item.key)
                saveExpanded()
                scheduleSidebarReload()
            } else {
                Task { await collapse(item.key) }
            }
        case .query, .status:
            return
        }
    }

    /// Closes `key` and everything open under it, also rows not in view.
    func collapse(_ key: String) async {
        let plan: CollapsePlan
        do {
            plan = try await Core.collapsePlan(key: key, expanded: expanded, objectExpanded: objectExpanded)
        } catch {
            plan = CollapsePlan(workspace: key.hasPrefix("objects:") ? [] : [key], objects: key.hasPrefix("objects:") ? [key] : [])
        }
        expanded.subtract(plan.workspace)
        objectExpanded.subtract(plan.objects)
        saveExpanded()
        await reloadSidebar()
    }

    // MARK: Drawing

    var filterText: String {
        filter.trimmingCharacters(in: .whitespaces)
    }

    /// Draws the sidebar again soon; several changes in a row draw once.
    func scheduleSidebarReload() {
        guard sidebarReload == nil else { return }
        sidebarReload = Task {
            try? await Task.sleep(for: .milliseconds(30))
            sidebarReload = nil
            await reloadSidebar()
        }
    }

    /// Asks the core for the sidebar and loads what open rows need.
    func reloadSidebar() async {
        sidebarGeneration += 1
        let generation = sidebarGeneration
        do {
            let items = try await Core.sidebarItems(filter: filterText, expanded: expanded, objectExpanded: objectExpanded)
            // An answer to an older request never replaces a newer one.
            guard generation == sidebarGeneration else { return }
            sidebar = items
            noteSelectedObject()
            loadNeeded(items)
        } catch {
            // The last drawing stays; the next change draws again.
        }
    }

    /// Asks for the children of open object rows nobody asked for yet (opened in this run while
    /// the tree loaded, or open since the last run).
    private func loadNeeded(_ items: [SidebarItem]) {
        for item in items {
            if case .status(let owner, let connectionId, _, true) = item.kind, !expanding.contains(owner) {
                expanding.insert(owner)
                Task {
                    await runObjects(connectionId, key: owner) {
                        try await Core.expandObject(connectionId: connectionId, key: owner)
                    }
                    expanding.remove(owner)
                }
            }
            loadNeeded(item.children)
        }
    }

    /// The row with `key` in the sidebar as drawn.
    func sidebarItem(_ key: String) -> SidebarItem? {
        func find(_ items: [SidebarItem]) -> SidebarItem? {
            for item in items {
                if item.key == key { return item }
                if let hit = find(item.children) { return hit }
            }
            return nil
        }
        return find(sidebar)
    }

    /// Keeps the selected object node in step with the sidebar.
    func noteSelectedObject() {
        guard let selection, selection.hasPrefix("objects:") else {
            if selectedObject != nil { selectedObject = nil }
            return
        }
        if let item = sidebarItem(selection), case .object(let node, let menu) = item.kind {
            let current = SelectedObject(node: node, menu: menu)
            if selectedObject != current { selectedObject = current }
        } else if selectedObject?.node.key != selection {
            selectedObject = nil
        }
    }

    /// Whether `key` still names something: a node of the tree, or an object of a connection
    /// that still exists.
    func isShown(_ key: String) -> Bool {
        if key.hasPrefix("objects:") {
            guard let connectionId = selectedObject?.node.connectionId ?? sidebarItem(key).flatMap(objectConnection) else {
                return false
            }
            return connection(connectionId) != nil
        }
        return node(for: key) != nil
    }

    private func objectConnection(_ item: SidebarItem) -> String? {
        if case .object(let node, _) = item.kind { return node.connectionId }
        return nil
    }

    // MARK: Browsing

    func isBrowsing(_ connectionId: String) -> Bool {
        objectStates[connectionId]?.browsing ?? false
    }

    /// Whether system objects show for `connectionId`: the choice of this run, else its option.
    func includesSystemObjects(_ connection: ConnectionProfile) -> Bool {
        objectStates[connection.id]?.includeSystem ?? connection.options.showSystemObjects
    }

    /// Starts browsing a connection's objects.
    func browse(_ connectionId: String, includeSystem: Bool? = nil) async {
        await runObjects(connectionId, key: nil) {
            try await Core.browseObjects(connectionId: connectionId, includeSystem: includeSystem)
        }
    }

    /// Loads the tree, or a node's children, again.
    func refreshObjects(_ connectionId: String, key: String?) async {
        await runObjects(connectionId, key: key) {
            try await Core.refreshObjects(connectionId: connectionId, key: key)
        }
    }

    /// Tries a failed load again; the status row's button.
    func retryObjects(_ connectionId: String, key: String?) async {
        await runObjects(connectionId, key: key) {
            try await Core.retryObjects(connectionId: connectionId, key: key)
        }
    }

    func setIncludeSystemObjects(_ connectionId: String, _ include: Bool) async {
        await runObjects(connectionId, key: nil) {
            try await Core.setIncludeSystemObjects(connectionId: connectionId, include: include)
        }
    }

    /// Stops browsing: the tree goes, and the sessions it opened on other databases close.
    func stopBrowsing(_ connectionId: String) async {
        do {
            try await Core.stopBrowsing(connectionId: connectionId)
        } catch {
            alert = AlertMessage(title: "Could not close the object browser", message: error.localizedDescription)
        }
        browserSessions = browserSessions.filter { $0.value != connectionId }
        await noteObjectsState(connectionId)
        await reloadSidebar()
    }

    /// Runs an object browser call and answers what it asks for: a session (then calls again,
    /// once), or a new session after the connection was edited.
    func runObjects(_ connectionId: String, key: String?, _ call: @escaping () async throws -> ObjectStep) async {
        var askedForSession = false
        loop: while true {
            let step: ObjectStep
            do {
                step = try await call()
            } catch {
                alert = AlertMessage(title: "Could not load the objects", message: error.localizedDescription)
                break loop
            }
            switch step {
            case .done(let lost):
                forgetLostSessions(lost)
                break loop
            case .needsSession(let database):
                if askedForSession {
                    // The session just handed over is not the one asked for (the browser
                    // stopped meanwhile): leave the row as it is.
                    break loop
                }
                askedForSession = true
                guard await openObjectSession(connectionId, database: database) else {
                    try? await Core.objectSessionCancelled(connectionId: connectionId, key: key)
                    break loop
                }
            case .reconnect:
                await reconnectObjects(connectionId)
                break loop
            }
        }
        await noteObjectsState(connectionId)
        scheduleSidebarReload()
    }

    /// Opens the session a step asked for and hands it to the browser: the connection's own
    /// (`database` nil), or one on another PostgreSQL database. False when the user cancelled a
    /// prompt or the connect failed (the failure is shown).
    func openObjectSession(_ connectionId: String, database: String?) async -> Bool {
        let key = "\(connectionId)\u{0}\(database ?? "")"
        if let open = sessionOpens[key] {
            return await open.value
        }
        let open = Task { () -> Bool in
            await self.openSession(connectionId, database: database)
        }
        sessionOpens[key] = open
        let opened = await open.value
        sessionOpens[key] = nil
        return opened
    }

    private func openSession(_ connectionId: String, database: String?) async -> Bool {
        let sessionId: String
        if let database {
            guard let connection = connection(connectionId) else { return false }
            do {
                let step = try await prompter.drive(try await Core.connect(connectionId, database: database))
                guard case .connected(let session, let warnings) = step else { return false }
                if !warnings.isEmpty {
                    alert = AlertMessage(title: "Connected to \(connection.name)", message: warnings.joined(separator: "\n\n"))
                }
                browserSessions[session.id] = connectionId
                sessionId = session.id
            } catch let error as VarveError {
                alert = AlertMessage(title: error.title, message: error.fullMessage)
                return false
            } catch {
                alert = AlertMessage(title: "Could not connect", message: error.localizedDescription)
                return false
            }
        } else {
            guard let session = await ensureSession(connectionId) else { return false }
            sessionId = session.id
        }
        do {
            try await Core.attachObjectSession(connectionId: connectionId, database: database, sessionId: sessionId)
        } catch {
            alert = AlertMessage(title: "Could not load the objects", message: error.localizedDescription)
            return false
        }
        return true
    }

    /// The connection was edited since its session opened: close the session and the tree,
    /// open a new session and browse again, keeping the system object choice.
    private func reconnectObjects(_ connectionId: String) async {
        let include = objectStates[connectionId]?.includeSystem
        await disconnect(connectionId)
        await browse(connectionId, includeSystem: include)
    }

    /// Forgets a session of the object browser the core says is gone (lost on another call,
    /// such as the overview's): its connection's own, or one on another database.
    func objectSessionLost(_ connectionId: String, sessionId: String) async {
        if browserSessions[sessionId] != nil {
            browserSessions[sessionId] = nil
            try? await Core.objectSessionGone(connectionId: connectionId, sessionId: sessionId)
        } else {
            sessionLost(connectionId)
        }
    }

    /// Forgets sessions the core says are gone.
    private func forgetLostSessions(_ lost: [String]) {
        for id in lost {
            sessions.removeAll { $0.id == id }
            browserSessions[id] = nil
        }
    }

    private func noteObjectsState(_ connectionId: String) async {
        if let state = try? await Core.objectsState(connectionId: connectionId) {
            objectStates[connectionId] = state
        }
    }

    // MARK: Actions

    /// Runs a menu entry or the default action of an object node.
    func runObjectAction(_ action: ObjectAction, on node: ObjectNode) {
        switch action {
        case .overview:
            selection = node.key
        case .refresh:
            Task { await refreshObjects(node.connectionId, key: node.key) }
        case .copyName, .copyQualified:
            guard let connection = connection(node.connectionId) else { return }
            Task {
                do {
                    let text = try await Core.objectCopyText(node, engine: connection.engine, action: action)
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(text, forType: .string)
                } catch {
                    alert = AlertMessage(title: "Could not copy", message: error.localizedDescription)
                }
            }
        case .open, .data, .browseKeys:
            // Their screens come with later phases; the menus do not offer them yet.
            return
        }
    }

    /// Opens the overview of a connection: browses it and selects the database its session is
    /// on (else the first one).
    func openOverview(_ connection: ConnectionProfile) async {
        let key = "connection:\(connection.id)"
        if filterText.isEmpty, !expanded.contains(key) {
            expanded.insert(key)
            saveExpanded()
        }
        await browse(connection.id)
        await reloadSidebar()
        guard let item = sidebarItem(key) else { return }
        let databases = item.children.compactMap { child -> ObjectNode? in
            if case .object(let node, _) = child.kind, node.type == .database { return node }
            return nil
        }
        if let target = databases.first(where: \.current) ?? databases.first {
            selection = target.key
        }
    }
}
