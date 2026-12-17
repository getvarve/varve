import AppKit
import SwiftUI
import VarveKit

@main
struct VarveApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate
    @State private var model = AppModel()

    var body: some Scene {
        Window("Varve", id: "main") {
            ContentView()
                .environment(model)
                .frame(minWidth: 760, minHeight: 480)
                .task { await model.start() }
        }
        .defaultSize(width: 1180, height: 760)
        .commands { VarveCommands(model: model) }
    }
}

/// The menu items of the app, next to the ones macOS gives every window.
struct VarveCommands: Commands {
    let model: AppModel

    var body: some Commands {
        CommandGroup(after: .newItem) {
            Button("New connection…") { model.beginNewConnection() }
                .keyboardShortcut("n")
                .disabled(!model.isReady)
            Button("New folder…") { model.beginNewFolder() }
                .keyboardShortcut("n", modifiers: [.command, .shift])
                .disabled(!model.isReady)
        }
        CommandGroup(after: .toolbar) {
            Button("Reload connections") {
                Task { await model.reload() }
            }
            .keyboardShortcut("r")
            .disabled(!model.isReady)
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }

    func applicationWillTerminate(_ notification: Notification) {
        // Cached secrets are wiped before the process goes away, as in the Tauri app.
        Core.shutdown()
    }
}
