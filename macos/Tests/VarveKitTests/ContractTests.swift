import Foundation
import Testing
@testable import VarveKit

/// The fixtures are answers of the core, written by `crates/ffi` (`swift_fixtures_match_the_answers`,
/// `VARVE_UPDATE_FIXTURES=1`). The Rust test fails when the answers change shape; these fail when
/// the Swift models no longer read them.
@Suite struct ContractTests {
    private func fixture(_ name: String) throws -> String {
        let url = try #require(Bundle.module.url(forResource: name, withExtension: "json", subdirectory: "Fixtures"))
        return try String(contentsOf: url, encoding: .utf8)
    }

    @Test func readsTheWorkspaceTree() throws {
        let tree = try Core.decode(fixture("workspace_tree"), as: [TreeNode].self)
        // Folders, then connections, then saved queries; the attached query also shows at the top
        // level, where its folder (none) puts it.
        #expect(tree.map(\.name) == ["Local development", "Webshop", "Sessions cache", "Largest tables"])

        guard case .folder(_, _, let local) = tree[0] else {
            Issue.record("the first node is no folder")
            return
        }
        guard case .connection(_, let postgres, let address, let attached) = local[0] else {
            Issue.record("the first child is no connection")
            return
        }
        #expect(postgres.engine == .postgres)
        #expect(address == "localhost:54318")
        #expect(attached.count == 1)
        if case .query(_, let query, let isAttached) = attached[0] {
            #expect(isAttached)
            #expect(query.connectionId == postgres.id)
        } else {
            Issue.record("the attached child is no saved query")
        }

        guard case .folder(_, _, let webshop) = tree[1] else {
            Issue.record("the second node is no folder")
            return
        }
        #expect(webshop.map(\.name) == ["Reporting", "Orders", "Orders staging", "Open orders"])
    }

    @Test func aQueryHasNoChildrenAndAConnectionWithoutQueriesNone() throws {
        let tree = try Core.decode(fixture("workspace_tree"), as: [TreeNode].self)
        let cache = try #require(tree.first { $0.name == "Sessions cache" })
        #expect(cache.children == nil)
        let query = try #require(tree.last)
        #expect(query.children == nil)
    }

    @Test func readsTheFlatRecords() throws {
        let records = try Core.decode(fixture("tree"), as: WorkspaceRecords.self)
        #expect(records.folders.count == 3)
        #expect(records.connections.count == 7)
        #expect(records.queries.count == 2)
        #expect(records.connections.contains { $0.environment == .production })
    }

    @Test func readsDisplayInfoAndAppInfo() throws {
        let display = try Core.decode(fixture("display_info"), as: DisplayInfo.self)
        #expect(display.engine(.mariadb)?.name == "MariaDB")
        #expect(display.environment(.production)?.tag == "Prod")
        let info = try Core.decode(fixture("app_info"), as: AppInfo.self)
        #expect(!info.version.isEmpty)
    }
}

@Suite struct ErrorTests {
    @Test func servicesErrorsKeepTheirKindAndMessage() {
        #expect(throws: VarveError(kind: .invalid, message: "A folder needs a name.")) {
            _ = try Core.decode(#"{"error":{"kind":"invalid","message":"A folder needs a name."}}"#, as: Folder.self)
        }
    }

    @Test func nestedErrorsGiveTheirMessage() throws {
        do {
            _ = try Core.decode(
                #"{"error":{"kind":"session","error":{"kind":"connect","message":"connection refused"}}}"#,
                as: Folder.self)
            Issue.record("no error")
        } catch let error as VarveError {
            #expect(error.kind == .session)
            #expect(error.message == "connection refused")
            let details = try JSONSerialization.jsonObject(with: error.details) as? [String: Any]
            #expect((details?["error"] as? [String: Any])?["kind"] as? String == "connect")
        }
    }

    @Test func aSecretRequiredErrorSaysWhichSecret() throws {
        do {
            _ = try Core.decode(#"{"error":{"kind":"secretRequired","secret":"ssh_password"}}"#, as: Folder.self)
            Issue.record("no error")
        } catch let error as VarveError {
            #expect(error.kind == .secretRequired)
            #expect(error.message == "A ssh password is needed.")
        }
    }

    @Test func unknownKindsAndUnreadableAnswersAreErrorsToo() throws {
        do {
            _ = try Core.decode(#"{"error":{"kind":"somethingNew","message":"x"}}"#, as: Folder.self)
        } catch let error as VarveError {
            #expect(error.kind == .other("somethingNew"))
        }
        do {
            _ = try Core.decode("not json", as: Folder.self)
        } catch let error as VarveError {
            #expect(error.kind == .internal)
        }
        do {
            _ = try Core.decode(#"{"ok":{"unexpected":true}}"#, as: Folder.self)
        } catch let error as VarveError {
            #expect(error.kind == .internal)
        }
    }

    @Test func nullAnswersDecodeAsNothing() throws {
        _ = try Core.decode(#"{"ok":null}"#, as: Core.Nothing.self)
    }
}
