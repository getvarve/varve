import Foundation
import Observation
import VarveKit

/// What the editor sheet is opened for.
struct EditorRequest: Identifiable {
    let id = UUID()
    /// The saved connection to edit; nil for a new one.
    var connectionId: String?
    /// Where a new connection goes.
    var folderId: String?
    var engine: Engine?
}

/// A tab of the editor.
enum EditorTab: String, CaseIterable, Identifiable {
    case general, ssh, tls, advanced

    var id: String { rawValue }

    var title: String {
        switch self {
        case .general: "General"
        case .ssh: "SSH"
        case .tls: "TLS"
        case .advanced: "Advanced"
        }
    }

    /// The tab that shows the field at `path` (`ssh.host`, `options.initSql`).
    static func of(_ path: String) -> EditorTab {
        if path.hasPrefix("ssh.") { return .ssh }
        if path.hasPrefix("tls.") { return .tls }
        if path == "environment" || (path.hasPrefix("options.") && path != "options.redisDb") { return .advanced }
        return .general
    }
}

/// The state of the connection editor: the form as typed, what the core says about it, and the
/// test. The core validates, stores and tests; this keeps what the sheet shows.
@Observable
final class ConnectionEditorModel {
    enum TestState: Equatable {
        case idle
        case running
        case connected(server: ServerInfo, latencyMs: UInt64)
        case failed(title: String, message: String)
    }

    let request: EditorRequest
    var form: ConnectionForm {
        didSet { if form != oldValue { formChanged() } }
    }
    /// The form as last loaded or saved, to tell whether closing loses anything.
    private var baseline: ConnectionForm
    /// The saved profile, once there is one (after the first save of a new connection too).
    private(set) var current: ConnectionProfile?
    private(set) var required: Set<String> = []
    /// Broken fields, by path; shown once the user tried to save or test.
    private(set) var issues: [String: String] = [:]
    private var showIssues = false
    private var testKey: String?
    var tab: EditorTab = .general
    private(set) var test: TestState = .idle
    private(set) var saving = false
    /// A message about the whole form, under it.
    var notice: String?
    /// Change a saved secret instead of showing "Saved in keychain".
    var changePassword = false
    var changeSSHSecret = false
    var changeTLSPassphrase = false
    let prompter = ConnectPrompter()
    @ObservationIgnored private var checkTask: Task<Void, Never>?

    /// The editor of `loaded`, the form the core gave for `request`.
    init(request: EditorRequest, loaded: EditorForm) {
        self.request = request
        form = loaded.form
        baseline = loaded.form
        current = loaded.profile
        required = Set(loaded.required)
    }

    /// The form the core gives for `request`: an empty one, or the saved profile's.
    static func load(_ request: EditorRequest) async throws -> EditorForm {
        if let id = request.connectionId {
            return try await Core.connectionForm(id: id)
        }
        return try await Core.newConnectionForm(engine: request.engine, folderId: request.folderId)
    }

    var title: String {
        if let current { return "Edit \(current.name)" }
        return request.connectionId == nil ? "New connection" : "Edit connection"
    }

    var isDirty: Bool { form != baseline }

    var isRedis: Bool { form.engine == .redis }

    /// The SSH secret the form asks for, and whether one is saved for it.
    var savedSSHSecret: Bool {
        guard let kind = form.sshSecretKind else { return false }
        return current?.savedSecrets.contains(kind) ?? false
    }

    var savedPassword: Bool { current?.savedSecrets.contains(.dbPassword) ?? false }

    /// The client key passphrase applies while TLS is on and a key file is set.
    var usesClientKey: Bool {
        form.tls.mode != .disable && !form.tls.clientKeyPath.trimmingCharacters(in: .whitespaces).isEmpty
    }

    /// A saved passphrase belongs to the key file it was saved for (the core drops it when the
    /// path changes).
    var savedTLSPassphrase: Bool {
        (current?.savedSecrets.contains(.tlsKeyPassphrase) ?? false)
            && current?.tls.clientKeyPath == form.tls.clientKeyPath.trimmingCharacters(in: .whitespaces)
    }

    /// Tabs with a broken field.
    var tabsWithIssues: Set<EditorTab> {
        Set(issues.keys.map(EditorTab.of))
    }

    func isRequired(_ path: String) -> Bool { required.contains(path) }

    func issue(_ path: String) -> String? { issues[path] }

    /// Picks another engine; the core clears what only the old one used.
    func choose(engine: Engine) async {
        guard engine != form.engine else { return }
        do {
            let switched = try await Core.switchEngine(of: form, to: engine)
            form = switched.form
            required = Set(switched.required)
        } catch {
            notice = error.localizedDescription
        }
    }

    /// Saves the form. Returns the profile when the sheet may close.
    func save() async -> ConnectionProfile? {
        guard !saving else { return nil }
        saving = true
        notice = nil
        defer { saving = false }
        do {
            switch try await Core.saveConnectionForm(form, id: current?.id) {
            case .saved(let profile, let warning):
                current = profile
                baseline = form
                if let warning {
                    // Stay open so the warning is read; the connection is saved.
                    notice = warning
                    return nil
                }
                return profile
            case .invalid(let issues, let message):
                show(issues)
                notice = message
            case .failed(let profile, let message):
                if let profile {
                    current = profile
                    baseline = form
                }
                notice = message
            }
        } catch {
            notice = (error as? VarveError)?.fullMessage ?? error.localizedDescription
        }
        return nil
    }

    /// Tests the form; prompts for what the saved profile is missing.
    func runTest() async {
        guard test != .running else { return }
        test = .running
        // The result describes this form: a check still on its way for the same form must not
        // clear it, so the key it is compared with is the tested form's.
        checkTask?.cancel()
        if let check = try? await Core.checkConnectionForm(form) {
            required = Set(check.required)
            testKey = check.testKey
        }
        do {
            let first = try await Core.testConnectionForm(form, id: current?.id)
            let step = try await prompter.drive(first) { [weak self] secret in
                // The prompt's answer replaces the outdated field.
                self?.clearTyped(secret)
            }
            switch step {
            case .tested(let result, let warnings):
                test = .connected(server: result.server, latencyMs: result.latencyMs)
                if !warnings.isEmpty { notice = warnings.joined(separator: "\n") }
            case .testFailed(let title, let message):
                test = .failed(title: title, message: message)
            case .invalid(let issues):
                test = .idle
                show(issues)
            case .connected, .askSecret, .trustHostKey, .cancelled:
                test = .idle
            }
            if let id = current?.id, let refreshed = try? await Core.connectionForm(id: id).profile {
                current = refreshed
            }
        } catch let error as VarveError {
            test = .failed(title: error.title, message: error.fullMessage)
        } catch {
            test = .failed(title: "Something went wrong", message: error.localizedDescription)
        }
    }

    /// Removes a saved secret from the keychain.
    func forget(_ kind: SecretKind) async {
        guard let id = current?.id else { return }
        do {
            current = try await Core.forgetSecret(kind, of: id)
        } catch {
            notice = (error as? VarveError)?.fullMessage ?? error.localizedDescription
        }
    }

    private func clearTyped(_ secret: SecretKind) {
        switch secret {
        case .dbPassword: form.password = ""
        case .tlsKeyPassphrase: form.tls.passphrase = ""
        case .sshPassword, .sshKeyPassphrase: form.ssh.secret = ""
        }
    }

    private func show(_ list: [FormIssue]) {
        showIssues = true
        issues = Dictionary(list.map { ($0.field, $0.message) }, uniquingKeysWith: { first, _ in first })
        if let first = list.first {
            tab = EditorTab.of(first.field)
        }
    }

    /// Asks the core about the form after a short pause: which fields are required now, the
    /// issues once they are shown, and whether a test result still describes the form.
    private func formChanged() {
        checkTask?.cancel()
        let form = form
        checkTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(150))
            guard !Task.isCancelled, let check = try? await Core.checkConnectionForm(form) else { return }
            self?.apply(check)
        }
    }

    private func apply(_ check: FormCheck) {
        required = Set(check.required)
        if showIssues {
            issues = Dictionary(check.issues.map { ($0.field, $0.message) }, uniquingKeysWith: { first, _ in first })
        }
        // A result is about the settings it tested: changing how or where to connect clears it.
        if check.testKey != testKey {
            testKey = check.testKey
            if test != .running { test = .idle }
        }
    }
}
