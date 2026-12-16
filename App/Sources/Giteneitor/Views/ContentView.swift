import AppKit
import SwiftUI

struct ContentView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        NavigationSplitView {
            SidebarView()
                .navigationSplitViewColumnWidth(min: 220, ideal: 270, max: 380)
        } detail: {
            detail
                .frame(minWidth: 480)
                .overlay(alignment: .top) { ToastOverlay() }
        }
        .overlay {
            if model.isPalettePresented {
                CommandPalette()
            }
        }
        .sheet(item: $model.errorDetails) { details in
            ErrorDetailsSheet(details: details)
        }
        .background(WindowReader { model.mainWindow = $0 })
    }

    @ViewBuilder private var detail: some View {
        switch model.selection {
        case .repo:
            if let repo = model.selectedRepo {
                RepoView(repo: repo)
                    .id(repo.id)
            } else {
                emptyState
            }
        case .group(let name):
            GroupView(name: name)
                .id(name)
        case nil:
            emptyState
        }
    }

    @ViewBuilder private var emptyState: some View {
        if model.repos.isEmpty && !model.isScanning {
            ContentUnavailableView {
                Label("No Repositories", systemImage: "folder.badge.plus")
            } description: {
                Text("Add a folder that contains your git repositories. Each subfolder becomes a group.")
            } actions: {
                Button("Add Folder…") { model.chooseRootFolder() }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.large)
            }
        } else {
            ContentUnavailableView {
                Label("Choose a Repository", systemImage: "arrow.triangle.branch")
            } description: {
                Text("Select a repository or a group in the sidebar. ⌘K to search.")
            }
        }
    }
}

/// Gives the `NSWindow` that hosts the view, so the model knows when the main window is key.
private struct WindowReader: NSViewRepresentable {
    let onWindow: (NSWindow) -> Void

    func makeNSView(context: Context) -> WindowReaderView {
        let view = WindowReaderView()
        view.onWindow = onWindow
        return view
    }

    func updateNSView(_ view: WindowReaderView, context: Context) {}

    final class WindowReaderView: NSView {
        var onWindow: ((NSWindow) -> Void)?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            // Only when added: on close the model's weak reference clears by itself.
            if let window { onWindow?(window) }
        }
    }
}
