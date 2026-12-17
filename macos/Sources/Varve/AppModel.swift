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
    /// The tree the sidebar shows: the whole tree, or what matches ``filter``.
    private(set) var shownTree: [TreeNode] = []
    private(set) var display: DisplayInfo?
    private(set) var info: AppInfo?
    /// The key of the selected node.
    var selection: String?
    /// The sidebar's filter text.
    var filter = "" {
        didSet { if filter != oldValue { Task { await applyFilter() } } }
    }
    /// The name of a folder being created, while the sheet asks for it.
    var newFolder: NewFolder?
    /// A failure to show.
    var alert: AlertMessage?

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
            phase = .ready
            await reload()
            listenForChanges()
        } catch {
            phase = .failed(error.localizedDescription)
        }
    }

    /// Loads the tree again.
    func reload() async {
        do {
            tree = try await Core.workspaceTree()
            await applyFilter()
            if let selection, node(for: selection) == nil {
                self.selection = nil
            }
        } catch {
            alert = AlertMessage(title: "Could not load the connections", message: error.localizedDescription)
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

    private func applyFilter() async {
        let text = filter.trimmingCharacters(in: .whitespaces)
        if text.isEmpty {
            shownTree = tree
            return
        }
        do {
            // The core filters, so every interface keeps the same nodes.
            shownTree = try await Core.workspaceTree(filter: text)
        } catch {
            shownTree = tree
        }
    }

    private func listenForChanges() {
        Task { [weak self] in
            for await event in Core.events() where event.name == CoreEvent.recordsChanged {
                await self?.reload()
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
