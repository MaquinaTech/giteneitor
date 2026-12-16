import AppKit
import SwiftUI

@main
struct GiteneitorApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate

    var body: some Scene {
        @Bindable var model = delegate.model
        Window("Giteneitor", id: "main") {
            ContentView()
                .environment(model)
                .frame(minWidth: 760, minHeight: 500)
                .onAppear {
                    Trace.mark("window visible")
                    DebugSnapshot.runIfRequested(model: model)
                }
        }
        .defaultSize(width: 1240, height: 780)
        .windowResizability(.contentMinSize)
        .windowToolbarStyle(.unified)
        .commands { AppCommands(model: model) }

        Settings {
            SettingsView()
                .environment(model)
        }

        // A key-path binding: SwiftUI can tell it hasn't changed. A `Binding(get:set:)` built here is new on every
        // evaluation, which makes SwiftUI update the scenes again, re-entrantly, until the stack overflows.
        MenuBarExtra(isInserted: $model.settings.showMenuBarExtra) {
            MenuBarView()
                .environment(model)
        } label: {
            Image(systemName: "arrow.triangle.branch")
                .accessibilityLabel(Text(verbatim: "Giteneitor"))
        }
        .menuBarExtraStyle(.window)
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    /// Owned here so that quitting can check for running git operations.
    let model = AppModel()

    func applicationDidFinishLaunching(_ notification: Notification) {
        // Needed when the bare executable runs outside an .app bundle (development). An .app is activated
        // by the system, and must not steal the focus when it is opened at login.
        if Bundle.main.bundleURL.pathExtension != "app" {
            NSApp.setActivationPolicy(.regular)
            NSApp.activate()
        }
        // ⌘= is a hidden alias of "Bigger Text" (⌘+): on US-style layouts "+" needs Shift.
        NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [model] event in
            guard event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command,
                  event.charactersIgnoringModifiers == "="
            else { return event }
            MainActor.assumeIsolated { model.adjustCodeFontSize(by: 1) }
            return nil
        }
    }

    /// With the menu bar icon, closing the window keeps the app running.
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        !model.settings.showMenuBarExtra
    }

    /// Quitting while git runs (a push, a commit with hooks) could leave it half done: ask first.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        let busy = model.busyRepos
        guard !busy.isEmpty else { return .terminateNow }
        let alert = NSAlert()
        alert.messageText = String(localized: "Git is still working")
        let names = busy.map(\.name).joined(separator: ", ")
        alert.informativeText = String(localized: "Still running in \(names). Quitting now could leave the operation half done.")
        alert.addButton(withTitle: String(localized: "Quit When Finished"))
        alert.addButton(withTitle: String(localized: "Cancel"))
        alert.addButton(withTitle: String(localized: "Quit Now"))
        switch alert.runModal() {
        case .alertFirstButtonReturn:
            Task {
                await model.waitForOperations()
                NSApp.reply(toApplicationShouldTerminate: true)
            }
            return .terminateLater
        case .alertThirdButtonReturn:
            return .terminateNow
        default:
            return .terminateCancel
        }
    }
}
