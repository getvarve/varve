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
        #expect(display.tlsMode(.verifyCA)?.label == "verify-ca")
        #expect(display.tlsModes.count == TLSMode.allCases.count)
    }

    @Test func readsTheEditorForms() throws {
        let new = try Core.decode(fixture("connection_form_new"), as: EditorForm.self)
        #expect(new.form.engine == .postgres)
        #expect(new.form.host == "localhost")
        #expect(new.form.savePassword)
        #expect(new.form.ssh.auth == .password)
        #expect(new.profile == nil)
        #expect(new.required.contains("name"))

        let loaded = try Core.decode(fixture("connection_form_load"), as: EditorForm.self)
        let profile = try #require(loaded.profile)
        #expect(loaded.form.name == profile.name)
        #expect(loaded.form.password.isEmpty)

        let check = try Core.decode(fixture("connection_form_check"), as: FormCheck.self)
        #expect(check.issues.isEmpty)
        #expect(check.testKey?.count == 64)
    }

    @Test func readsASaveOutcome() throws {
        guard case .saved(let profile, let warning) = try Core.decode(fixture("connection_form_save"), as: SaveOutcome.self)
        else {
            Issue.record("not saved")
            return
        }
        #expect(profile.name == "Fixture")
        #expect(profile.savedSecrets.isEmpty)
        #expect(profile.tls.mode == .prefer)
        #expect(warning == nil)
    }

    @Test func readsTheConnectPrompts() throws {
        guard case .askSecret(let request) = try Core.decode(fixture("connect_ask_secret"), as: ConnectStep.self)
        else {
            Issue.record("no secret prompt")
            return
        }
        #expect(request.flowId == 3)
        #expect(request.secret == .dbPassword)
        #expect(request.reason?.isEmpty == false)
        #expect(request.connectionName == "Orders")
        #expect(request.engine == .postgres)
        #expect(request.details.first?.label == "Server")

        guard case .trustHostKey(let keyFlow, let code, let fingerprints, let server) = try Core.decode(
            fixture("connect_trust_host_key"), as: ConnectStep.self)
        else {
            Issue.record("no host key prompt")
            return
        }
        #expect(keyFlow == 4)
        #expect(code == "host_key_unknown")
        #expect(fingerprints.count == 1)
        #expect(server == "bastion.example.com:22")
    }

    @Test func aServicesErrorCarriesItsTitle() throws {
        do {
            _ = try Core.decode(fixture("error_not_found"), as: ConnectStep.self)
            Issue.record("no error")
        } catch let error as VarveError {
            #expect(error.kind == .notFound)
            #expect(error.title == "Not found")
            #expect(error.fullMessage == error.message)
        }
    }

    @Test func readsARunThatWorked() throws {
        guard case .done(let done) = try Core.decode(fixture("query_run_done"), as: RunView.self) else {
            Issue.record("not a finished run")
            return
        }
        #expect(done.runId == 7)
        #expect(done.openResult == 1)
        #expect(done.elapsed == "1.50 s")
        #expect(done.notices == [ServerNotice(severity: "NOTICE", message: "table created")])
        #expect(done.results.first == .command(tag: "UPDATE 2", rowsAffected: 2))
        guard case .rows(let columns, let rows, let truncated) = done.results[1] else {
            Issue.record("the second result has no rows")
            return
        }
        #expect(columns.map(\.name) == ["id"])
        #expect(rows.map { $0[0].kind } == [.number, .null])
        #expect(!truncated)
    }

    @Test func readsARunThatFailed() throws {
        guard case .failed(let failed) = try Core.decode(fixture("query_run_failed"), as: RunView.self) else {
            Issue.record("not a failed run")
            return
        }
        #expect(failed.error.title == "Query failed")
        #expect(failed.error.code == "42P01")
        #expect(failed.error.hint == "Check the schema.")
        #expect(failed.mark?.range == NSRange(location: 14, length: 4))
        #expect(failed.mark?.line == 1)
        #expect(failed.partial == ["Statement 1 completed before the failure."])
        #expect(failed.results.count == 1)
        #expect(!failed.lost)
        #expect(!failed.cancelled)
    }

    @Test func readsAConfirmation() throws {
        guard case .confirm(let confirm) = try Core.decode(fixture("query_run_confirm"), as: RunView.self) else {
            Issue.record("not a confirmation")
            return
        }
        #expect(confirm.connectionName == "Orders")
        #expect(confirm.environment == .production)
        #expect(confirm.typedName)
        #expect(confirm.statements == [StatementCount(label: "DELETE without WHERE", count: 1)])
    }

    @Test func readsTheQueryHistory() throws {
        let history = try Core.decode(fixture("query_history"), as: [HistoryEntry].self)
        #expect(history.map(\.statement) == ["SELECT 1"])
        #expect(history.first?.outcome == .success)
        #expect(history.first?.duration == "38 ms")
        #expect(history.first?.action == "query.executed")
    }

    @Test func readsSavedQueryAnswers() throws {
        guard case .saved(let query) = try Core.decode(fixture("saved_query_save"), as: SaveQueryOutcome.self) else {
            Issue.record("the query was not saved")
            return
        }
        #expect(query.name == "Fixture query")
        #expect(query.tags == ["a"])
        #expect(SavedQueryForm(query) == SavedQueryForm(name: "Fixture query", tags: "a", sql: "SELECT 1"))

        struct Issues: Decodable { var issues: [FormIssue] }
        let check = try Core.decode(fixture("saved_query_check"), as: Issues.self)
        #expect(check.issues.map(\.field) == ["name", "sql"])
    }

    @Test func readsSyntaxSpansAndCompletions() throws {
        // `SELECT 'a' -- b\nFROM t WHERE n = 1` in the PostgreSQL dialect.
        let spans = try Core.decode(fixture("sql_highlight"), as: HighlightAnswer.self).spans
        #expect(spans.first == SyntaxSpan(range: NSRange(location: 0, length: 6), style: .keyword))
        #expect(spans.map(\.style) == [.keyword, .string, .comment, .keyword, .keyword, .number])
        #expect(spans.last?.range == NSRange(location: 33, length: 1))

        let completion = try Core.decode(fixture("sql_complete"), as: CompleteAnswer.self).completion
        #expect(completion?.range == NSRange(location: 9, length: 2))
        #expect(completion?.words.prefix(2) == ["FREE", "FROM"])
    }

    @Test func refusesSpansThatAreNotInThrees() {
        #expect(throws: (any Error).self) {
            _ = try Core.decode(#"{"ok":{"spans":[0,6]}}"#, as: HighlightAnswer.self)
        }
        #expect(throws: (any Error).self) {
            _ = try Core.decode(#"{"ok":{"spans":[0,6,9]}}"#, as: HighlightAnswer.self)
        }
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

    @Test func theServerDetailAndHintGoUnderTheMessage() throws {
        let text = #"""
            {"error":{"kind":"session","error":{"kind":"driver","error":{"kind":"auth","message":"m"}},
            "presented":{"title":"Authentication failed","message":"m","code":"28P01","hint":"Check it."}}}
            """#
        do {
            _ = try Core.decode(text, as: Folder.self)
            Issue.record("no error")
        } catch let error as VarveError {
            #expect(error.title == "Authentication failed")
            #expect(error.code == "28P01")
            #expect(error.fullMessage == "m\n\nHint: Check it.")
        }
    }

    @Test func nullAnswersDecodeAsNothing() throws {
        _ = try Core.decode(#"{"ok":null}"#, as: Core.Nothing.self)
    }
}
