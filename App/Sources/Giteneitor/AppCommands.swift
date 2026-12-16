import SwiftUI

/// The "Repository" menu and its keyboard shortcuts, plus text size in the View menu.
///
/// Shortcuts avoid the standard text-editing ones (⇧⌘↑/↓ select to the start or end of a text, so they are
/// not used), and repository commands only act while the main window has the focus (`canRunCommands`).
struct AppCommands: Commands {
    let model: AppModel

    var body: some Commands {
        CommandGroup(after: .newItem) {
            Button("Search…") { model.isPalettePresented.toggle() }
                .keyboardShortcut("k")
                .disabled(!model.isMainWindowKey)
        }

        CommandGroup(after: .toolbar) {
            Button("Bigger Text") { model.adjustCodeFontSize(by: 1) }
                .keyboardShortcut("+")
            Button("Smaller Text") { model.adjustCodeFontSize(by: -1) }
                .keyboardShortcut("-")
            Button("Actual Size") { model.adjustCodeFontSize(by: nil) }
                .keyboardShortcut("0")
            Divider()
        }

        CommandMenu("Repository") {
            RepositoryMenu(model: model)
        }
    }
}

/// Content of the "Repository" menu. A view rather than part of `AppCommands.body`, so that it only updates
/// with the state it reads, and keeps the commands' body small.
private struct RepositoryMenu: View {
    let model: AppModel

    /// The repository the commands act on: `nil` while a sheet, the palette or another window has the focus.
    private var repo: RepoModel? { model.canRunCommands ? model.selectedRepo : nil }

    var body: some View {
        Button("Commit") { if let repo { Task { await repo.commit(andPush: false) } } }
            .keyboardShortcut(.return)
            .disabled(!(repo?.canCommit ?? false))
        Button("Commit and Push") { if let repo { Task { await repo.commit(andPush: true) } } }
            .keyboardShortcut(.return, modifiers: [.command, .shift])
            .disabled(!(repo?.canCommitAndPush ?? false))
        Divider()
        Button("Pull") { if let repo { Task { await repo.pull() } } }
            .keyboardShortcut("l", modifiers: [.command, .shift])
            .disabled(!(repo?.canPull ?? false) || repo?.isBusy == true)
        Button("Push") { if let repo { Task { await repo.push() } } }
            .keyboardShortcut("p", modifiers: [.command, .shift])
            .disabled(!(repo?.canPush ?? false) || repo?.isBusy == true)
        Button("Fetch") { if let repo { Task { await repo.fetch() } } }
            .keyboardShortcut("f", modifiers: [.command, .option])
            .disabled(repo == nil || repo?.isBusy == true)
        Button("Fetch All") { Task { await model.fetchAll(quiet: false) } }
            .disabled(model.repos.isEmpty)
        Divider()
        Button("Switch Branch…") { model.isBranchPickerPresented = true }
            .keyboardShortcut("b")
            .disabled(repo == nil)
        Button("Merge Branch…") { model.isMergeSheetPresented = true }
            .keyboardShortcut("m", modifiers: [.command, .shift])
            .disabled(repo == nil || repo?.operation != nil)
        Divider()
        Button("Stage All") { if let repo { Task { await repo.stageAll() } } }
            .keyboardShortcut("a", modifiers: [.command, .shift])
            .disabled(!(repo?.canStageAll ?? false))
        Button("Refresh") {
            if let repo { repo.refresh(reloadDiff: true) } else { Task { await model.refreshAllNow() } }
        }
        .keyboardShortcut("r")
        .disabled(!model.isMainWindowKey)
        Divider()
        Button(String(localized: "Open in \(Openers.appName(Openers.editorURL(settings: model.settings)))")) {
            if let repo { Openers.openInEditor(repo.url, settings: model.settings) }
        }
        .keyboardShortcut("e", modifiers: [.command, .shift])
        .disabled(repo == nil)
        Button(String(localized: "Open in \(Openers.appName(Openers.terminalURL(settings: model.settings)))")) {
            if let repo { Openers.openInTerminal(repo.url, settings: model.settings) }
        }
        .keyboardShortcut("t", modifiers: [.command, .shift])
        .disabled(repo == nil)
        Button("Show in Finder") { if let repo { Openers.revealInFinder(repo.url) } }
            .keyboardShortcut("r", modifiers: [.command, .shift])
            .disabled(repo == nil)
        Button(repo?.remoteWeb?.openTitle ?? String(localized: "Open in Browser")) {
            if let repo { Task { await Openers.openOnWeb(repo, app: model) } }
        }
        .keyboardShortcut("o", modifiers: [.command, .shift])
        .disabled(repo == nil)
    }
}
