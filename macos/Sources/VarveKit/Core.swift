import CVarve
import Foundation
import Synchronization

/// Varve's services (crates/ffi), one method per call.
///
/// Calls run on the core's own threads and never block the caller: ``call(_:_:as:)`` suspends
/// until the answer arrives. Cancelling the calling task cancels the call; it then throws
/// ``VarveError`` with kind ``VarveError/Kind/cancelled``.
///
/// Method names and request keys are those of the Tauri commands (`tree`, `create_folder`,
/// camelCase arguments); `crates/ffi/src/api.rs` lists the methods.
public enum Core {
    /// Starts the core: opens `app.db` in `dataDirectory` (default: `VARVE_DATA_DIR`, else
    /// `~/Library/Application Support/Varve`) and starts the services. Once per process.
    ///
    /// - Parameter memorySecrets: keep secrets in memory only (as `VARVE_SECRETS=memory`).
    @concurrent
    public static func start(appVersion: String, dataDirectory: URL?, memorySecrets: Bool) async throws {
        let config = StartConfig(
            appVersion: appVersion,
            dataDir: dataDirectory?.path(percentEncoded: false),
            memorySecrets: memorySecrets
        )
        let json = String(decoding: try encoder.encode(config), as: UTF8.self)
        guard let answer = varve_init(json) else {
            throw VarveError(kind: .internal, message: "The core gave no answer.")
        }
        defer { varve_free(answer) }
        _ = try decode(String(cString: answer), as: Nothing.self)
        EventHub.shared.install()
    }

    /// Runs `method` with `request` and decodes its answer.
    public static func call<Answer: Decodable & Sendable>(
        _ method: String,
        _ request: some Encodable & Sendable,
        as type: Answer.Type = Answer.self
    ) async throws -> Answer {
        let json = String(decoding: try encoder.encode(request), as: UTF8.self)
        let text = try await raw(method, json)
        return try decode(text, as: Answer.self)
    }

    /// Runs a method that takes no request.
    public static func call<Answer: Decodable & Sendable>(
        _ method: String,
        as type: Answer.Type = Answer.self
    ) async throws -> Answer {
        try await call(method, Empty(), as: type)
    }

    /// Forgets cached secrets and TLS keys; call it when the app quits.
    public static func shutdown() {
        varve_shutdown()
    }

    /// The events of the core, from now on, until the stream is dropped.
    public static func events() -> AsyncStream<CoreEvent> {
        EventHub.shared.stream()
    }

    /// Runs `method` and returns the answer text.
    static func raw(_ method: String, _ request: String) async throws -> String {
        let call = PendingCall()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<String, any Error>) in
                call.start(method, request, continuation)
            }
        } onCancel: {
            call.cancel()
        }
    }

    /// Decodes an answer of the core: the value under `ok`, or the error under `error`.
    static func decode<Answer: Decodable>(_ text: String, as type: Answer.Type) throws -> Answer {
        let data = Data(text.utf8)
        let envelope: ErrorEnvelope
        do {
            envelope = try decoder.decode(ErrorEnvelope.self, from: data)
        } catch {
            throw VarveError(kind: .internal, message: "The core gave an answer the app cannot read: \(error)")
        }
        if let error = envelope.error {
            throw error
        }
        if Answer.self == Nothing.self, let nothing = Nothing() as? Answer {
            return nothing
        }
        do {
            return try decoder.decode(OkEnvelope<Answer>.self, from: data).ok
        } catch {
            throw VarveError(kind: .internal, message: "The core's answer does not fit \(Answer.self): \(error)")
        }
    }

    static let encoder = JSONEncoder()
    static let decoder = JSONDecoder()

    /// The request of a method that takes none.
    public struct Empty: Codable, Sendable {
        public init() {}
    }

    /// The answer of a method that answers `null`.
    public struct Nothing: Decodable, Sendable {
        public init() {}
    }

    private struct StartConfig: Encodable {
        var appVersion: String
        var dataDir: String?
        var memorySecrets: Bool
    }

    private struct ErrorEnvelope: Decodable {
        var error: VarveError?
    }

    private struct OkEnvelope<Value: Decodable>: Decodable {
        var ok: Value
    }
}

/// One call on its way: holds the continuation until the core answers, and the call id for
/// cancelling. The core calls back on its own thread, exactly once.
private final class PendingCall: Sendable {
    private struct State {
        var id: UInt64?
        var cancelled = false
        var continuation: CheckedContinuation<String, any Error>?
    }

    private let state = Mutex(State())

    func start(_ method: String, _ request: String, _ continuation: CheckedContinuation<String, any Error>) {
        let alreadyCancelled = state.withLock { state -> Bool in
            state.continuation = continuation
            return state.cancelled
        }
        if alreadyCancelled {
            finish(with: .failure(VarveError(kind: .cancelled, message: "The call was cancelled.")))
            return
        }
        // Retained until the callback ran; it releases.
        let context = Unmanaged.passRetained(self).toOpaque()
        let id = varve_call(method, request, { context, answer in
            guard let context else { return }
            let call = Unmanaged<PendingCall>.fromOpaque(context).takeRetainedValue()
            let text = answer.map { String(cString: $0) }
                ?? #"{"error":{"kind":"internal","message":"The core gave no answer."}}"#
            call.finish(with: .success(text))
        }, context)
        let cancelNow = state.withLock { state -> Bool in
            state.id = id == 0 ? nil : id
            return state.cancelled
        }
        if cancelNow, id != 0 {
            varve_cancel(id)
        }
    }

    func cancel() {
        let id = state.withLock { state -> UInt64? in
            state.cancelled = true
            return state.id
        }
        // Without an id the call has not reached the core yet: start(_:_:_:) sees the flag.
        if let id {
            varve_cancel(id)
        }
    }

    private func finish(with result: Result<String, any Error>) {
        let continuation = state.withLock { state -> CheckedContinuation<String, any Error>? in
            defer { state.continuation = nil }
            return state.continuation
        }
        continuation?.resume(with: result)
    }
}

/// An event of the core: its name (`varve://records-changed`) and its payload as JSON.
public struct CoreEvent: Sendable {
    public var name: String
    public var payload: Data

    /// Decodes the payload.
    public func decode<Payload: Decodable>(_ type: Payload.Type) throws -> Payload {
        try JSONDecoder().decode(Payload.self, from: payload)
    }

    /// `RECORDS_CHANGED_EVENT`: folders, connections or saved queries changed outside the app's
    /// own calls (an MCP tool).
    public static let recordsChanged = "varve://records-changed"
    /// `SETTINGS_CHANGED_EVENT`: settings changed outside the settings window.
    public static let settingsChanged = "varve://settings-changed"
}

/// Hands the core's events to every open stream.
final class EventHub: Sendable {
    static let shared = EventHub()

    private let continuations = Mutex([UUID: AsyncStream<CoreEvent>.Continuation]())
    private let installed = Mutex(false)

    /// Points the core's event handler at this hub, once. The hub lives as long as the process.
    func install() {
        let first = installed.withLock { done -> Bool in
            defer { done = true }
            return !done
        }
        guard first else { return }
        let context = Unmanaged.passUnretained(self).toOpaque()
        varve_set_event_handler({ context, text in
            guard let context, let text else { return }
            Unmanaged<EventHub>.fromOpaque(context).takeUnretainedValue().receive(String(cString: text))
        }, context)
    }

    func stream() -> AsyncStream<CoreEvent> {
        let id = UUID()
        return AsyncStream { continuation in
            continuations.withLock { $0[id] = continuation }
            continuation.onTermination = { [weak self] _ in
                _ = self?.continuations.withLock { $0.removeValue(forKey: id) }
            }
        }
    }

    private func receive(_ text: String) {
        guard
            let object = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any],
            let name = object["event"] as? String
        else { return }
        let payload = (try? JSONSerialization.data(
            withJSONObject: object["payload"] ?? NSNull(),
            options: [.fragmentsAllowed]
        )) ?? Data("null".utf8)
        let event = CoreEvent(name: name, payload: payload)
        for continuation in continuations.withLock({ Array($0.values) }) {
            continuation.yield(event)
        }
    }
}
