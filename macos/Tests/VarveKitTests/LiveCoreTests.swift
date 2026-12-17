import Foundation
import Testing
@testable import VarveKit

/// The real bridge: starts the core (once per process) in a fresh data directory with secrets in
/// memory, then calls it, cancels a call and checks the refusals.
@Suite struct LiveCoreTests {
    @Test func startsCallsAndRefuses() async throws {
        let directory = FileManager.default.temporaryDirectory
            .appending(path: "varve-kit-tests-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: directory) }

        try await Core.start(appVersion: "0.0.1-test", dataDirectory: directory, memorySecrets: true)
        await #expect(throws: VarveError.self) {
            try await Core.start(appVersion: "0.0.1-test", dataDirectory: directory, memorySecrets: true)
        }

        let info = try await Core.appInfo()
        #expect(info.version == "0.0.1-test")
        #expect(URL(filePath: info.dataDir).standardizedFileURL == directory.standardizedFileURL)
        #expect(try await Core.workspaceTree().isEmpty)

        let folder: Folder = try await Core.call(
            "create_folder", ["name": "Webshop"] as [String: String])
        #expect(folder.name == "Webshop")
        let tree = try await Core.workspaceTree()
        #expect(tree.map(\.key) == ["folder:\(folder.id)"])
        #expect(try await Core.workspaceTree(filter: "nothing").isEmpty)

        do {
            let _: Folder = try await Core.call("create_folder", ["name": "  "] as [String: String])
            Issue.record("an empty name was accepted")
        } catch let error as VarveError {
            #expect(error.kind == .invalid)
        }

        do {
            let _: Core.Nothing = try await Core.call("no_such_method")
            Issue.record("an unknown method answered")
        } catch let error as VarveError {
            #expect(error.kind == .unknownMethod)
        }

        // The editor: a new form, a save that keeps the typed password in memory only, the form
        // of the saved profile, and a delete.
        var form = try await Core.newConnectionForm(engine: .mysql, folderId: folder.id).form
        #expect(form.folderId == folder.id)
        let empty = try await Core.checkConnectionForm(form)
        #expect(empty.issues.map(\.field) == ["name"])
        form.name = "Shop"
        form.password = "typed"
        form.savePassword = false
        guard case .saved(let profile, _) = try await Core.saveConnectionForm(form, id: nil) else {
            Issue.record("the form was not saved")
            return
        }
        #expect(profile.engine == .mysql)
        #expect(profile.savedSecrets.isEmpty)
        let loaded = try await Core.connectionForm(id: profile.id)
        #expect(loaded.form.name == "Shop")
        #expect(loaded.form.password.isEmpty)
        let copy = try await Core.duplicateConnection(profile.id)
        #expect(copy.id != profile.id)
        try await Core.deleteConnection(copy.id)
        try await Core.deleteConnection(profile.id)
        do {
            _ = try await Core.connect(profile.id)
            Issue.record("a deleted connection connected")
        } catch let error as VarveError {
            #expect(error.kind == .notFound)
            #expect(error.title == "Not found")
        }

        // A task cancelled before its call reaches the core answers `cancelled` without calling.
        let task = Task { () async throws -> [TreeNode] in
            withUnsafeCurrentTask { $0?.cancel() }
            return try await Core.workspaceTree()
        }
        do {
            _ = try await task.value
            Issue.record("a cancelled call answered")
        } catch let error as VarveError {
            #expect(error.kind == .cancelled)
        }
    }
}

