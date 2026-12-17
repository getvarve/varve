import AppKit
import SwiftUI
import VarveKit

/// The connection editor: a sheet with the tabs General, SSH, TLS and Advanced, a test and Save.
/// Shows a spinner until the core has given the form.
struct ConnectionEditorView: View {
    let request: EditorRequest
    @State private var loaded: Result<EditorForm, any Error>?

    var body: some View {
        Group {
            switch loaded {
            case nil:
                ProgressView()
                    .controlSize(.small)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            case .failure(let error):
                LoadFailed(message: error.localizedDescription)
            case .success(let form):
                EditorContent(model: ConnectionEditorModel(request: request, loaded: form))
            }
        }
        .frame(width: 680, height: 660)
        .task {
            do {
                loaded = .success(try await ConnectionEditorModel.load(request))
            } catch {
                loaded = .failure(error)
            }
        }
    }
}

private struct LoadFailed: View {
    @Environment(AppModel.self) private var app
    let message: String

    var body: some View {
        ContentUnavailableView {
            Label("Could not open the connection", systemImage: "exclamationmark.triangle")
        } description: {
            Text(message)
        } actions: {
            Button("Close") { app.editor = nil }
                .keyboardShortcut(.cancelAction)
        }
    }
}

/// The loaded editor.
private struct EditorContent: View {
    @Environment(AppModel.self) private var app
    @State var model: ConnectionEditorModel
    @State private var askDiscard = false

    var body: some View {
        VStack(spacing: 0) {
            SheetTitle(model.title)
            EditorTabs(model: model)
            Divider()
            EditorFooter(model: model, cancel: close, save: save)
        }
        .navigationTitle(model.title)
        .connectPrompts(model.prompter)
        .onExitCommand(perform: close)
        .confirmationDialog("Discard changes?", isPresented: $askDiscard) {
            Button("Discard", role: .destructive) {
                app.editor = nil
                // A save that stored the profile before a later step failed shows in the tree.
                if model.current != nil { Task { await app.reload() } }
            }
        } message: {
            Text("Your changes to this connection are not saved.")
        }
    }

    private func close() {
        if model.isDirty {
            askDiscard = true
        } else {
            app.editor = nil
            if model.current != nil { Task { await app.reload() } }
        }
    }

    private func save() {
        Task {
            if let profile = await model.save() {
                app.editor = nil
                await app.reload()
                app.selection = "connection:\(profile.id)"
            } else if model.current != nil {
                await app.reload()
            }
        }
    }
}

/// The tab picker and the form of the chosen tab.
private struct EditorTabs: View {
    @Bindable var model: ConnectionEditorModel

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                EngineBadge(engine: model.form.engine)
                Picker("Connection settings", selection: $model.tab) {
                    ForEach(EditorTab.allCases) { tab in
                        tabLabel(tab).tag(tab)
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .fixedSize()
                Spacer()
                EnvironmentTag(environment: model.form.environment)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
            Group {
                switch model.tab {
                case .general: GeneralTab(model: model)
                case .ssh: SSHTab(model: model)
                case .tls: TLSTab(model: model)
                case .advanced: AdvancedTab(model: model)
                }
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
        }
    }

    private func tabLabel(_ tab: EditorTab) -> Text {
        if model.tabsWithIssues.contains(tab) {
            return Text("\(tab.title) \(Image(systemName: "exclamationmark.circle.fill"))")
                .accessibilityLabel("\(tab.title), has errors")
        }
        if tab == .ssh, model.form.ssh.enabled {
            return Text("\(tab.title) \(Image(systemName: "circle.fill"))")
                .accessibilityLabel("\(tab.title), enabled")
        }
        return Text(tab.title)
    }
}

// MARK: - Tabs

private struct GeneralTab: View {
    @Environment(AppModel.self) private var app
    @Bindable var model: ConnectionEditorModel

    var body: some View {
        Form {
            Section {
                EditorField("Name", path: "name", model: model) {
                    TextField("Name", text: $model.form.name, prompt: requiredPrompt("name"))
                }
                Picker("Folder", selection: $model.form.folderId) {
                    Text("None").tag("")
                    ForEach(app.folderChoices, id: \.id) { choice in
                        Text(String(repeating: "    ", count: choice.depth) + choice.name).tag(choice.id)
                    }
                }
                LabeledContent("Color") {
                    ColorChoice(selection: $model.form.color)
                }
            }
            Section {
                Picker("Engine", selection: engine) {
                    ForEach(Engine.allCases, id: \.self) { engine in
                        Text(app.display?.engine(engine)?.name ?? engine.rawValue)
                            .help(app.display?.engine(engine)?.versions ?? "")
                            .tag(engine)
                    }
                }
                .pickerStyle(.segmented)
                EditorField(
                    "Host", path: "host", model: model,
                    help: model.form.ssh.enabled
                        ? "Resolved from the SSH host \(model.form.ssh.host.isEmpty ? "(not set)" : model.form.ssh.host)" : nil
                ) {
                    TextField("Host", text: $model.form.host, prompt: requiredPrompt("host"))
                        .monospaced()
                }
                EditorField("Port", path: "port", model: model) {
                    TextField(
                        "Port", text: $model.form.port,
                        prompt: Text(app.display?.engine(model.form.engine).map { String($0.defaultPort) } ?? "")
                    )
                    .monospaced()
                }
                if model.isRedis {
                    EditorField("Database number", path: "options.redisDb", model: model) {
                        TextField("Database number", text: $model.form.options.redisDb).monospaced()
                    }
                } else {
                    let postgres = model.form.engine == .postgres
                    EditorField(postgres ? "Database" : "Default schema", path: "database", model: model) {
                        TextField(
                            postgres ? "Database" : "Default schema", text: $model.form.database,
                            prompt: Text(postgres ? "Same as the user name" : "None")
                        )
                        .monospaced()
                    }
                }
                EditorField(model.isRedis ? "ACL user" : "Username", path: "username", model: model) {
                    TextField(
                        model.isRedis ? "ACL user" : "Username", text: $model.form.username,
                        prompt: model.isRedis ? Text("default") : requiredPrompt("username")
                    )
                    .monospaced()
                }
                SecretField(
                    label: "Password",
                    saved: model.savedPassword,
                    changing: $model.changePassword,
                    value: $model.form.password,
                    save: $model.form.savePassword,
                    placeholder: model.savedPassword ? "New password" : "Leave empty to be asked when you connect",
                    forget: { Task { await model.forget(.dbPassword) } }
                )
            }
            NoticeSection(model: model)
        }
    }

    private var engine: Binding<Engine> {
        Binding(get: { model.form.engine }, set: { engine in Task { await model.choose(engine: engine) } })
    }

    private func requiredPrompt(_ path: String) -> Text? {
        model.isRequired(path) ? Text("Required") : nil
    }
}

private struct SSHTab: View {
    @Bindable var model: ConnectionEditorModel

    var body: some View {
        Form {
            Section {
                Toggle(isOn: $model.form.ssh.enabled) {
                    Text("Connect through an SSH tunnel")
                    Text("The database host is reached from the SSH server. One tunnel is shared by every tab of this connection.")
                }
            }
            Section {
                EditorField("SSH host", path: "ssh.host", model: model) {
                    TextField("SSH host", text: $model.form.ssh.host, prompt: required("ssh.host")).monospaced()
                }
                EditorField("Port", path: "ssh.port", model: model) {
                    TextField("Port", text: $model.form.ssh.port, prompt: required("ssh.port")).monospaced()
                }
                EditorField("SSH user", path: "ssh.username", model: model) {
                    TextField("SSH user", text: $model.form.ssh.username, prompt: required("ssh.username")).monospaced()
                }
                Picker("Authentication", selection: $model.form.ssh.auth) {
                    Text("Password").tag(SSHAuth.password)
                    Text("Key file").tag(SSHAuth.keyFile)
                    Text("SSH agent").tag(SSHAuth.agent)
                }
                .pickerStyle(.segmented)
                if model.form.ssh.auth == .keyFile {
                    EditorField(
                        "Private key file", path: "ssh.keyPath", model: model,
                        help: "The key stays on disk; only its path is stored, on this device."
                    ) {
                        FileField(
                            label: "Private key file", path: $model.form.ssh.keyPath,
                            placeholder: "~/.ssh/id_ed25519", chooserTitle: "Choose the SSH private key",
                            startIn: FileManager.default.homeDirectoryForCurrentUser.appending(path: ".ssh")
                        )
                    }
                }
                if model.form.ssh.auth == .agent {
                    Text("The SSH agent of your system provides the key. Nothing is stored in Varve.")
                        .foregroundStyle(.secondary)
                } else {
                    let password = model.form.ssh.auth == .password
                    SecretField(
                        label: password ? "SSH password" : "Key passphrase",
                        saved: model.savedSSHSecret,
                        changing: $model.changeSSHSecret,
                        value: $model.form.ssh.secret,
                        save: $model.form.ssh.saveSecret,
                        placeholder: model.savedSSHSecret
                            ? (password ? "New password" : "New passphrase")
                            : (password ? "Leave empty to be asked when you connect" : "Leave empty for a key without passphrase"),
                        forget: {
                            if let kind = model.form.sshSecretKind { Task { await model.forget(kind) } }
                        }
                    )
                }
            }
            .disabled(!model.form.ssh.enabled)
            Section {
                Label(
                    "Key files never leave this device: only their path is stored. Passphrases live in your system keychain. The first time you connect, Varve asks you to trust the server's host key.",
                    systemImage: "info.circle"
                )
                .foregroundStyle(.secondary)
            }
            NoticeSection(model: model)
        }
    }

    private func required(_ path: String) -> Text? {
        model.isRequired(path) ? Text("Required") : nil
    }
}

private struct TLSTab: View {
    @Environment(AppModel.self) private var app
    @Bindable var model: ConnectionEditorModel

    var body: some View {
        Form {
            Section {
                LabeledContent {
                    Picker("TLS mode", selection: $model.form.tls.mode) {
                        ForEach(TLSMode.allCases, id: \.self) { mode in
                            Text(app.display?.tlsMode(mode)?.label ?? mode.rawValue).tag(mode)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                } label: {
                    HelpLabel("TLS mode", help: app.display?.tlsMode(model.form.tls.mode)?.help)
                }
                if let issue = model.issue("tls.mode") {
                    FieldIssue(issue)
                }
                EditorField(
                    "CA certificate", path: "tls.caPath", model: model,
                    help: "Used by verify-ca and verify-full. Leave empty to use the system's trusted certificates."
                ) {
                    FileField(label: "CA certificate", path: $model.form.tls.caPath, placeholder: nil, chooserTitle: "Choose the CA certificate")
                }
                EditorField("Client certificate", path: "tls.clientCertPath", model: model) {
                    FileField(
                        label: "Client certificate", path: $model.form.tls.clientCertPath, placeholder: nil,
                        chooserTitle: "Choose the client certificate")
                }
                EditorField("Client key", path: "tls.clientKeyPath", model: model) {
                    FileField(
                        label: "Client key", path: $model.form.tls.clientKeyPath, placeholder: nil,
                        chooserTitle: "Choose the client key")
                }
                if model.usesClientKey {
                    SecretField(
                        label: "Key passphrase",
                        saved: model.savedTLSPassphrase,
                        changing: $model.changeTLSPassphrase,
                        value: $model.form.tls.passphrase,
                        save: $model.form.tls.savePassphrase,
                        placeholder: model.savedTLSPassphrase
                            ? "New passphrase" : "Leave empty for an unencrypted key; asked when you connect",
                        forget: { Task { await model.forget(.tlsKeyPassphrase) } }
                    )
                }
            }
            Section {
                Label(
                    "Certificate and key paths are stored for this device only. Encrypted keys (PKCS#8, or the older OpenSSL format) are unlocked with their passphrase, which lives in your system keychain or is asked for when you connect.",
                    systemImage: "info.circle"
                )
                .foregroundStyle(.secondary)
            }
            NoticeSection(model: model)
        }
    }
}

private struct AdvancedTab: View {
    @Environment(AppModel.self) private var app
    @Bindable var model: ConnectionEditorModel

    var body: some View {
        Form {
            Section("Safety") {
                LabeledContent {
                    Picker("Environment", selection: $model.form.environment) {
                        ForEach(ConnectionEnvironment.allCases, id: \.self) { environment in
                            Text(app.display?.environment(environment)?.label ?? environment.rawValue).tag(environment)
                        }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                } label: {
                    HelpLabel("Environment", help: app.display?.environment(model.form.environment)?.help)
                }
                Toggle(isOn: $model.form.options.readOnly) {
                    Text("Read-only connection")
                    Text(
                        model.isRedis
                            ? "Blocks write commands in the console, using the flags from COMMAND INFO."
                            : "Every session starts read-only, so statements cannot change data.")
                }
                let production = model.form.environment == .production
                Toggle(isOn: confirmDestructive(production: production)) {
                    Text(production ? "Confirm destructive statements (always on for production)" : "Confirm destructive statements")
                    Text(
                        model.isRedis
                            ? "Asks before commands such as FLUSHALL, FLUSHDB and DEL."
                            : "Asks before DROP, TRUNCATE, and DELETE or UPDATE without WHERE.")
                }
                .disabled(production)
                if !model.isRedis {
                    Toggle(isOn: $model.form.options.showSystemObjects) {
                        Text("Show system objects")
                        Text(
                            model.form.engine == .postgres
                                ? "Lists pg_catalog, information_schema and pg_toast in the tree."
                                : "Lists mysql, sys, information_schema and performance_schema in the tree.")
                    }
                }
            }
            Section("Session") {
                EditorField(
                    "Statement timeout (ms)", path: "options.statementTimeoutMs", model: model,
                    help: "Empty means no timeout."
                ) {
                    TextField("Statement timeout (ms)", text: $model.form.options.statementTimeoutMs).monospaced()
                }
                EditorField(
                    "Keepalive interval (s)", path: "options.keepaliveS", model: model,
                    help: "Also keeps the SSH tunnel open. Empty uses 15 s."
                ) {
                    TextField("Keepalive interval (s)", text: $model.form.options.keepaliveS).monospaced()
                }
                VStack(alignment: .leading, spacing: 6) {
                    Text(model.isRedis ? "Init commands (run on every new session)" : "Init SQL (runs on every new session)")
                    TextEditor(text: $model.form.options.initSql)
                        .font(.body.monospaced())
                        .frame(minHeight: 72)
                        .overlay(alignment: .topLeading) {
                            if model.form.options.initSql.isEmpty {
                                Text(model.isRedis ? "CLIENT NO-EVICT on" : "SET search_path TO public;")
                                    .font(.body.monospaced())
                                    .foregroundStyle(.tertiary)
                                    .padding(.leading, 5)
                                    .allowsHitTesting(false)
                            }
                        }
                    if let issue = model.issue("options.initSql") {
                        FieldIssue(issue)
                    }
                }
            }
            NoticeSection(model: model)
        }
    }

    private func confirmDestructive(production: Bool) -> Binding<Bool> {
        Binding(
            get: { production || model.form.options.confirmDestructive },
            set: { model.form.options.confirmDestructive = $0 }
        )
    }
}

// MARK: - Parts

/// A field with its label, its question mark and its validation error under it.
private struct EditorField<Content: View>: View {
    let label: String
    let path: String
    let model: ConnectionEditorModel
    let help: String?
    @ViewBuilder let content: Content

    init(_ label: String, path: String, model: ConnectionEditorModel, help: String? = nil, @ViewBuilder content: () -> Content) {
        self.label = label
        self.path = path
        self.model = model
        self.help = help
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            LabeledContent {
                content
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
            } label: {
                HelpLabel(label, help: help)
            }
            if let issue = model.issue(path) {
                FieldIssue(issue)
            }
        }
    }
}

/// A validation error under its field.
private struct FieldIssue: View {
    let message: String

    init(_ message: String) {
        self.message = message
    }

    var body: some View {
        Text(message)
            .font(.callout)
            .foregroundStyle(.red)
            .frame(maxWidth: .infinity, alignment: .trailing)
            .accessibilityLabel("Error: \(message)")
    }
}

/// A password or passphrase: "Saved in keychain" with Change and Forget, or a field to type it.
private struct SecretField: View {
    let label: String
    let saved: Bool
    @Binding var changing: Bool
    @Binding var value: String
    @Binding var save: Bool
    let placeholder: String
    let forget: () -> Void

    var body: some View {
        if saved && !changing {
            LabeledContent(label) {
                HStack {
                    Label("Saved in keychain", systemImage: "key.fill")
                        .foregroundStyle(.green)
                    Button("Change") { changing = true }
                    Button("Forget", action: forget)
                }
            }
        } else {
            LabeledContent(label) {
                SecureField(label, text: $value, prompt: Text(placeholder))
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
            }
            Toggle("Save in keychain on this device", isOn: $save)
        }
    }
}

/// A file path with a button that opens the file chooser.
private struct FileField: View {
    let label: String
    @Binding var path: String
    let placeholder: String?
    let chooserTitle: String
    var startIn: URL?

    var body: some View {
        HStack {
            TextField(label, text: $path, prompt: placeholder.map { Text($0) })
                .monospaced()
            Button("Choose…") {
                Task {
                    if let picked = await chooseFile(title: chooserTitle, startIn: startIn) {
                        path = picked
                    }
                }
            }
        }
    }

    private func chooseFile(title: String, startIn: URL?) async -> String? {
        let panel = NSOpenPanel()
        panel.title = title
        panel.message = title
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        // Keys and certificates often live in hidden folders (~/.ssh).
        panel.showsHiddenFiles = true
        if let startIn { panel.directoryURL = startIn }
        let response = await panel.begin()
        guard response == .OK, let url = panel.url else { return nil }
        return url.path(percentEncoded: false)
    }
}

/// The color tokens of a connection, as a row of swatches.
private struct ColorChoice: View {
    @Binding var selection: String

    var body: some View {
        HStack(spacing: 8) {
            ForEach(ConnectionColor.tokens, id: \.self) { token in
                swatch(token)
            }
            swatch("")
        }
    }

    private func swatch(_ token: String) -> some View {
        let selected = selection == token
        return Button {
            selection = token
        } label: {
            Circle()
                .fill(token.isEmpty ? AnyShapeStyle(.clear) : AnyShapeStyle(ConnectionColor.color(token)))
                .overlay {
                    if token.isEmpty {
                        Image(systemName: "slash.circle").foregroundStyle(.secondary)
                    }
                }
                .frame(width: 18, height: 18)
                .padding(2)
                .overlay(Circle().strokeBorder(selected ? Color.accentColor : .clear, lineWidth: 2))
        }
        .buttonStyle(.plain)
        .help(token.isEmpty ? "No color" : token.capitalized)
        .accessibilityLabel(token.isEmpty ? "No color" : token)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// A notice about the whole form (a refused save, a keychain warning).
private struct NoticeSection: View {
    let model: ConnectionEditorModel

    var body: some View {
        if let notice = model.notice {
            Section {
                Label(notice, systemImage: "exclamationmark.triangle.fill")
                    .foregroundStyle(.red)
                    .textSelection(.enabled)
            }
        }
    }
}

/// The test button with its result, and Cancel and Save.
private struct EditorFooter: View {
    @Environment(AppModel.self) private var app
    let model: ConnectionEditorModel
    let cancel: () -> Void
    let save: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            // The result gets the full width on its own line, so a long refusal wraps instead of
            // being cut off.
            testResult
                .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 12) {
                Button {
                    Task { await model.runTest() }
                } label: {
                    Label(model.test == .running ? "Testing…" : "Test connection", systemImage: "waveform.path.ecg")
                }
                .disabled(model.test == .running)
                Spacer(minLength: 12)
                Button("Cancel", action: cancel)
                    .keyboardShortcut(.cancelAction)
                Button(model.saving ? "Saving…" : "Save", action: save)
                    .keyboardShortcut(.defaultAction)
                    .disabled(model.saving)
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 14)
    }

    @ViewBuilder private var testResult: some View {
        switch model.test {
        case .idle, .running:
            EmptyView()
        case .connected(let server, let latencyMs):
            HStack(spacing: 6) {
                Label("Connected", systemImage: "checkmark.circle.fill")
                    .foregroundStyle(.green)
                Text("\(app.display?.engine(server.engine)?.name ?? server.engine.rawValue) \(server.version)")
                    .monospaced()
                Text("Latency \(latencyMs) ms")
                    .foregroundStyle(.secondary)
            }
        case .failed(let title, let message):
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .foregroundStyle(.red)
                    Text(message)
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                }
                .fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: "xmark.octagon.fill")
                    .foregroundStyle(.red)
            }
        }
    }
}

/// The engine's two letters on a tile, as in the sidebar's help.
struct EngineBadge: View {
    @Environment(AppModel.self) private var app
    let engine: Engine

    var body: some View {
        Text(app.display?.engine(engine)?.code ?? "")
            .font(.caption.bold().monospaced())
            .foregroundStyle(.white)
            .frame(width: 28, height: 28)
            .background(engine.tint, in: .rect(cornerRadius: 7))
            .accessibilityLabel(app.display?.engine(engine)?.name ?? engine.rawValue)
    }
}

/// The colors the editor offers (`COLOR_TOKENS` of the Vue editor); colors stay with each
/// interface, the core only checks that a token is a short lowercase word.
enum ConnectionColor {
    static let tokens = ["red", "amber", "green", "blue", "violet", "gray"]

    static func color(_ token: String) -> Color {
        switch token {
        case "red": .red
        case "amber": .orange
        case "green": .green
        case "blue": .blue
        case "violet": .purple
        case "gray": .gray
        default: .clear
        }
    }
}

extension Engine {
    /// The tile color of the engine, as the Tauri app's `--engine-*` tokens.
    var tint: Color {
        switch self {
        case .postgres: Color(red: 0x7F / 255, green: 0xA7 / 255, blue: 0xDC / 255)
        case .mysql: Color(red: 0xE0 / 255, green: 0xA0 / 255, blue: 0x6A / 255)
        case .mariadb: Color(red: 0xC2 / 255, green: 0xA8 / 255, blue: 0x8A / 255)
        case .redis: Color(red: 0xE0 / 255, green: 0x7A / 255, blue: 0x72 / 255)
        }
    }
}
