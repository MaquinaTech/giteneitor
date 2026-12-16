import SwiftUI

/// Menu bar summary: repositories with changes or waiting to sync.
struct MenuBarView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        let pending = model.repos.filter { $0.changeCount > 0 || ($0.head?.ahead ?? 0) > 0 || ($0.head?.behind ?? 0) > 0 }
        VStack(alignment: .leading, spacing: 0) {
            Label {
                Text(pending.isEmpty ? String(localized: "All up to date") : String(localized: "\(pending.count) repositories with pending work"))
                    .font(.headline)
            } icon: {
                Image(systemName: pending.isEmpty ? "checkmark.circle.fill" : "arrow.triangle.branch")
                    .foregroundStyle(pending.isEmpty ? StatusColor.added : Color.accentColor)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
            if !pending.isEmpty {
                Divider()
                ScrollView {
                    VStack(spacing: 2) {
                        ForEach(pending) { repo in
                            Button {
                                model.selection = .repo(repo.url)
                                showMainWindow()
                            } label: {
                                MenuBarRow(repo: repo)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(6)
                }
                .frame(maxHeight: 360)
            }
            Divider()
            HStack {
                Button("Fetch All") { Task { await model.fetchAll(quiet: false) } }
                Spacer()
                Button("Open Giteneitor") { showMainWindow() }
                    .buttonStyle(.borderedProminent)
            }
            .controlSize(.regular)
            .padding(12)
        }
        .frame(width: 340)
        // While the app is in the background file events only mark repositories as stale.
        .onAppear { model.refreshStaleRepos() }
    }

    private func showMainWindow() {
        openWindow(id: "main")
        NSApp.activate()
    }
}

/// A repository in the menu bar panel, highlighted under the pointer as a menu item.
private struct MenuBarRow: View {
    let repo: RepoModel
    @ViewLocalState private var isHovering = false

    var body: some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 1) {
                Text(repo.name).lineLimit(1)
                Text(repo.branchTitle).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
            }
            Spacer(minLength: 6)
            SyncBadge(head: repo.head)
            if repo.changeCount > 0 {
                CountBadge(count: repo.changeCount, tint: repo.operation != nil ? StatusColor.conflict : Color.accentColor)
                    .accessibilityLabel(String(localized: "\(repo.changeCount) changed files"))
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 5)
        .background(isHovering ? AnyShapeStyle(.quaternary) : AnyShapeStyle(.clear),
                    in: RoundedRectangle(cornerRadius: 8, style: .continuous))
        .contentShape(Rectangle())
        .onHover { isHovering = $0 }
    }
}
