import Observation
import SwiftUI
import VarveKit

/// A prompt the connect flow is waiting on.
enum ConnectPrompt: Identifiable {
    case secret(SecretRequest)
    case hostKey(flowId: UInt64, code: String, fingerprints: [String], server: String)

    var id: UInt64 {
        switch self {
        case .secret(let request): request.flowId
        case .hostKey(let flowId, _, _, _): flowId
        }
    }
}

/// The user's answer to a prompt.
enum PromptAnswer {
    case secret(value: String, save: Bool)
    case trust
    case cancel
}

/// Runs a connect to its end: shows each prompt the core asks for, waits for the answer and hands
/// it to the core, until the core connects, fails or the user cancels. One per place that shows
/// prompts (the window, the editor sheet), with ``SwiftUI/View/connectPrompts(_:)`` on its view.
@Observable
final class ConnectPrompter {
    /// The prompt on screen.
    var prompt: ConnectPrompt?
    @ObservationIgnored private var waiting: CheckedContinuation<PromptAnswer, Never>?
    /// Prompts of other connects waiting for the one on screen to be answered: two connects at
    /// once (the object browser opening a database while the editor connects) ask one at a time.
    @ObservationIgnored private var queue: [CheckedContinuation<Void, Never>] = []
    @ObservationIgnored private var asking = false

    /// Answers prompts until `step` ends: connected, tested, invalid, failed or cancelled.
    /// `answered` hears of each secret the user typed into a prompt.
    func drive(_ step: ConnectStep, answered: (SecretKind) -> Void = { _ in }) async throws -> ConnectStep {
        var step = step
        while true {
            switch step {
            case .askSecret(let request):
                switch await ask(.secret(request)) {
                case .secret(let value, let save):
                    answered(request.secret)
                    step = try await Core.answerConnect(flowId: request.flowId, secret: value, save: save)
                case .trust, .cancel:
                    step = try await Core.cancelConnect(flowId: request.flowId)
                }
            case .trustHostKey(let flowId, let code, let fingerprints, let server):
                let answer = await ask(.hostKey(flowId: flowId, code: code, fingerprints: fingerprints, server: server))
                if case .trust = answer {
                    step = try await Core.answerConnect(flowId: flowId, trust: true)
                } else {
                    step = try await Core.answerConnect(flowId: flowId, trust: false)
                }
            case .connected, .tested, .invalid, .testFailed, .cancelled:
                return step
            }
        }
    }

    /// The prompt's answer. Closing the prompt any other way (Escape) is a cancel.
    func respond(_ answer: PromptAnswer) {
        prompt = nil
        let waiting = waiting
        self.waiting = nil
        waiting?.resume(returning: answer)
    }

    private func ask(_ prompt: ConnectPrompt) async -> PromptAnswer {
        if asking {
            await withCheckedContinuation { queue.append($0) }
        }
        asking = true
        let answer = await withCheckedContinuation { continuation in
            waiting = continuation
            self.prompt = prompt
        }
        if queue.isEmpty {
            asking = false
        } else {
            // The next prompt's turn; `asking` stays set for it.
            queue.removeFirst().resume()
        }
        return answer
    }
}

extension View {
    /// Shows the prompts of `prompter` as sheets over this view.
    func connectPrompts(_ prompter: ConnectPrompter) -> some View {
        modifier(ConnectPromptsModifier(prompter: prompter))
    }
}

private struct ConnectPromptsModifier: ViewModifier {
    @Bindable var prompter: ConnectPrompter

    func body(content: Content) -> some View {
        content.sheet(item: $prompter.prompt, onDismiss: { prompter.respond(.cancel) }) { prompt in
            switch prompt {
            case .secret(let request):
                SecretPromptSheet(request: request) { prompter.respond($0) }
            case .hostKey(_, let code, let fingerprints, let server):
                HostKeySheet(changed: code == "host_key_changed", fingerprints: fingerprints, server: server) {
                    prompter.respond($0)
                }
            }
        }
    }
}

/// Asks for the password or passphrase a connect needs.
struct SecretPromptSheet: View {
    let request: SecretRequest
    let done: (PromptAnswer) -> Void
    @State private var value = ""
    @State private var save = true
    @State private var reveal = false
    @FocusState private var focused: Bool

    /// The refusal in plain words; the server's own message goes under it.
    private var refusal: String {
        switch request.secret {
        case .dbPassword: "The server refused this password."
        case .sshPassword: "The SSH server refused this password."
        case .sshKeyPassphrase: "The SSH key could not be used with this passphrase."
        case .tlsKeyPassphrase: "This passphrase does not unlock the TLS client key."
        }
    }

    private var label: String {
        request.secret.label.prefix(1).uppercased() + request.secret.label.dropFirst()
    }

    var body: some View {
        VStack(spacing: 0) {
            SheetTitle("Connect to \(request.connectionName)")
            form
        }
    }

    private var form: some View {
        Form {
            Section {
                Text("Secrets are never stored in the connection profile.")
                    .fixedSize(horizontal: false, vertical: true)
                // Only after a refused attempt: a missing secret is why the prompt opens.
                if let reason = request.reason {
                    Label {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(refusal)
                            Text(reason)
                                .font(.callout)
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }
                    } icon: {
                        Image(systemName: "exclamationmark.triangle.fill")
                    }
                    .foregroundStyle(.red)
                    .fixedSize(horizontal: false, vertical: true)
                }
            }
            Section {
                ForEach(request.details, id: \.self) { row in
                    LabeledContent(row.label) {
                        Text(row.value)
                            .monospaced()
                            .textSelection(.enabled)
                    }
                }
            }
            Section {
                LabeledContent(label) {
                    HStack {
                        Group {
                            if reveal {
                                TextField(label, text: $value)
                            } else {
                                SecureField(label, text: $value)
                            }
                        }
                        .labelsHidden()
                        .textFieldStyle(.roundedBorder)
                        .focused($focused)
                        .onSubmit(submit)
                        Button {
                        reveal.toggle()
                    } label: {
                        Image(systemName: reveal ? "eye.slash" : "eye")
                    }
                    .buttonStyle(.borderless)
                        .help(reveal ? "Hide what you typed" : "Show what you typed")
                        .accessibilityLabel(reveal ? "Hide what you typed" : "Show what you typed")
                    }
                }
                Toggle("Save in keychain on this device", isOn: $save)
            }
        }
        .formStyle(.grouped)
        .frame(width: 480)
        .navigationTitle("Connect to \(request.connectionName)")
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Cancel") { done(.cancel) }
            }
            ToolbarItem(placement: .confirmationAction) {
                Button("Connect", action: submit)
                    .disabled(value.isEmpty)
            }
        }
        .onAppear { focused = true }
    }

    private func submit() {
        guard !value.isEmpty else { return }
        done(.secret(value: value, save: save))
    }
}

/// Asks whether to trust an SSH server's host key: a first key, or one that changed.
struct HostKeySheet: View {
    let changed: Bool
    let fingerprints: [String]
    let server: String
    let done: (PromptAnswer) -> Void
    @State private var acknowledged = false

    private var recorded: String { changed ? fingerprints.first ?? "" : "" }
    private var presented: String { changed ? (fingerprints.dropFirst().first ?? "") : (fingerprints.first ?? "") }

    var body: some View {
        VStack(spacing: 0) {
            SheetTitle(changed ? "The SSH host key has changed" : "Trust this SSH server?")
            form
        }
    }

    private var form: some View {
        Form {
            Section {
                if changed {
                    Label {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("\(server) presented a different host key than the one you trusted before.")
                                .bold()
                            Text("This happens when the server was reinstalled or its keys were rotated. It can also mean someone is intercepting the connection. Do not continue unless the server's administrator confirms the new fingerprint.")
                        }
                        .fixedSize(horizontal: false, vertical: true)
                    } icon: {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.red)
                    }
                } else {
                    Text("This is the first connection to \(server) from this device. Compare the fingerprint with the one the server's administrator gave you before you trust it.")
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Section {
                if changed {
                    LabeledContent("Trusted before") {
                        Text(recorded).monospaced().textSelection(.enabled)
                    }
                }
                LabeledContent(changed ? "Presented now" : "Fingerprint") {
                    Text(presented).monospaced().textSelection(.enabled)
                }
            }
            if changed {
                Section {
                    Toggle("I checked the new fingerprint with the server's administrator.", isOn: $acknowledged)
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 560)
        .navigationTitle(changed ? "The SSH host key has changed" : "Trust this SSH server?")
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("Cancel") { done(.cancel) }
                    .keyboardShortcut(.defaultAction)
            }
            ToolbarItem(placement: .confirmationAction) {
                Button(changed ? "Trust new key and connect" : "Trust and connect") { done(.trust) }
                    .disabled(changed && !acknowledged)
            }
        }
    }
}
