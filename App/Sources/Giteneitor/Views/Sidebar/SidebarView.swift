import GiteneitorCore
import SwiftUI

struct SidebarView: View {
    @Environment(AppModel.self) private var model
    @ViewLocalState private var filter = ""

    var body: some View {
        @Bindable var model = model
        List(selection: $model.selection) {
            if filter.isEmpty {
                if !model.favorites.isEmpty {
                    Section("Favorites") {
                        ForEach(model.favorites) { repo in
                            RepoRow(repo: repo)
                                .tag(SidebarSelection.repo(repo.url))
                        }
                    }
                }
                ForEach(model.groups) { group in
                    Section {
                        if !group.name.isEmpty {
                            GroupRow(group: group)
                                .tag(SidebarSelection.group(group.name))
                        }
                        ForEach(group.repos) { repo in
                            RepoRow(repo: repo)
                                .tag(SidebarSelection.repo(repo.url))
                        }
                    } header: {
                        Text(group.name.isEmpty ? String(localized: "Other") : group.name)
                    }
                }
            } else {
                SearchResults(filter: filter)
            }
        }
        .listStyle(.sidebar)
        .searchable(text: $filter, placement: .sidebar, prompt: "Filter repositories or branches")
        .overlay {
            if model.isScanning && model.repos.isEmpty {
                ProgressView().controlSize(.small)
            }
        }
        // A bar, not a plain inset: rows scrolling under it fade out instead of showing through the text.
        .safeAreaBar(edge: .bottom, spacing: 0) { SidebarFooter() }
    }
}

/// Search results. A separate view so that typing does not rebuild the whole sidebar.
private struct SearchResults: View {
    @Environment(AppModel.self) private var model
    let filter: String

    var body: some View {
        let results = FuzzyMatcher.filter(model.repos, query: filter) { "\($0.name) \($0.currentBranch ?? "")" }
        Section("Results") {
            ForEach(results) { repo in
                RepoRow(repo: repo, showGroup: true)
                    .tag(SidebarSelection.repo(repo.url))
            }
            if results.isEmpty {
                Text("No repository or branch matches “\(filter)”")
                    .foregroundStyle(.secondary)
                    .selectionDisabled()
            }
        }
    }
}

/// Count of repositories and the rescan button. A separate view: it reads every repository's status, so
/// only it is redrawn when one changes, not the whole list.
private struct SidebarFooter: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        HStack(spacing: 8) {
            Text(summary)
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer(minLength: 4)
            Button {
                Task { await model.scanRepos() }
            } label: {
                Image(systemName: "arrow.clockwise")
                    .font(.callout)
                    .symbolEffect(.rotate, isActive: model.isScanning)
                    .frame(width: 22, height: 22)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.borderless)
            .help("Look for repositories again")
            .accessibilityLabel("Look for repositories again")
        }
        .padding(.leading, 16)
        .padding(.trailing, 10)
        .padding(.vertical, 6)
    }

    private var summary: String {
        let dirty = model.repos.filter { $0.changeCount > 0 }.count
        let repos = String(localized: "\(model.repos.count) repositories")
        return dirty > 0 ? repos + " · " + String(localized: "\(dirty) with changes") : repos
    }
}

/// Group summary row: opens the bulk-actions view.
private struct GroupRow: View {
    let group: RepoGroup

    var body: some View {
        let dirty = group.repos.filter { $0.changeCount > 0 }.count
        let branches = Set(group.repos.compactMap(\.currentBranch))
        HStack(spacing: 6) {
            Label {
                Text("Group Overview")
            } icon: {
                Image(systemName: "square.grid.2x2")
            }
            .foregroundStyle(.secondary)
            Spacer(minLength: 4)
            if branches.count == 1, let branch = branches.first {
                Image(systemName: "equal.circle")
                    .font(.caption)
                    .foregroundStyle(.tertiary)
                    .help(String(localized: "All on \(branch)"))
            }
            if dirty > 0 {
                CountBadge(count: dirty)
                    .help(String(localized: "\(dirty) with changes"))
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityLabel(dirty: dirty, branches: branches))
    }

    private func accessibilityLabel(dirty: Int, branches: Set<String>) -> String {
        var parts = [String(localized: "Overview of \(group.name)")]
        if dirty > 0 { parts.append(String(localized: "\(dirty) with changes")) }
        if branches.count == 1, let branch = branches.first { parts.append(String(localized: "All on \(branch)")) }
        return parts.joined(separator: ", ")
    }
}

struct RepoRow: View {
    let repo: RepoModel
    var showGroup = false

    var body: some View {
        HStack(spacing: 6) {
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 5) {
                    Text(repo.name)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if showGroup, let group = repo.group {
                        Text(group).font(.caption).foregroundStyle(.tertiary).lineLimit(1)
                    }
                }
                branchLine
            }
            .layoutPriority(1)
            Spacer(minLength: 2)
            if repo.isBusy {
                ProgressView().controlSize(.mini)
            } else {
                HStack(spacing: 4) {
                    SyncBadge(head: repo.head)
                    if repo.changeCount > 0 {
                        CountBadge(count: repo.changeCount,
                                   tint: repo.operation != nil ? StatusColor.conflict : Color.accentColor)
                            .help(String(localized: "\(repo.changeCount) changed files"))
                    }
                }
                .fixedSize()
            }
        }
        .padding(.vertical, 3)
        .contextMenu { RepoContextMenu(repo: repo) }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityLabel)
    }

    @ViewBuilder private var branchLine: some View {
        if let error = repo.loadError {
            Label {
                Text(error).lineLimit(1)
            } icon: {
                Image(systemName: "exclamationmark.triangle.fill")
            }
            .labelStyle(BranchLineLabelStyle())
            .foregroundStyle(StatusColor.removed)
        } else if repo.head != nil {
            Label {
                Text(repo.branchTitle)
                    .lineLimit(1)
                    .truncationMode(.middle)
            } icon: {
                Image(systemName: branchIcon)
                    .foregroundStyle(repo.operation != nil ? AnyShapeStyle(StatusColor.conflict) : AnyShapeStyle(.tertiary))
            }
            .labelStyle(BranchLineLabelStyle())
            .foregroundStyle(.secondary)
        }
    }

    private var branchIcon: String {
        if repo.operation != nil { return "arrow.triangle.merge" }
        if repo.isOnProtectedBranch { return "lock.fill" }
        if repo.currentBranch == nil { return "smallcircle.filled.circle" }
        return "arrow.triangle.branch"
    }

    private var accessibilityLabel: String {
        var parts = [repo.name]
        if showGroup, let group = repo.group { parts.append(group) }
        if let error = repo.loadError {
            parts.append(error)
        } else if repo.head != nil {
            parts.append(repo.isOnProtectedBranch ? String(localized: "protected branch \(repo.branchTitle)")
                                                  : String(localized: "branch \(repo.branchTitle)"))
        }
        if let operation = repo.operation { parts.append(String(localized: "\(operation.displayName) in progress")) }
        if repo.head?.upstreamGone == true { parts.append(String(localized: "remote branch deleted")) }
        if let behind = repo.head?.behind, behind > 0 { parts.append(String(localized: "\(behind) commits to pull")) }
        if let ahead = repo.head?.ahead, ahead > 0 { parts.append(String(localized: "\(ahead) commits to push")) }
        if repo.changeCount > 0 { parts.append(String(localized: "\(repo.changeCount) changed files")) }
        if let activity = repo.activity { parts.append(activity) }
        return parts.joined(separator: ", ")
    }
}

/// The small icon and text of a sidebar row's second line.
private struct BranchLineLabelStyle: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 3) {
            configuration.icon
                .font(.system(size: 9, weight: .semibold))
                .frame(width: 10)
            configuration.title
        }
        .font(.caption)
    }
}

/// Commits to pull (↓) and to push (↑), and a deleted remote branch.
struct SyncBadge: View {
    let ahead: Int
    let behind: Int
    /// The upstream's remote branch was deleted (`HeadState.upstreamGone`).
    var upstreamGone = false
    @Environment(\.backgroundProminence) private var prominence

    init(ahead: Int, behind: Int, upstreamGone: Bool = false) {
        self.ahead = ahead
        self.behind = behind
        self.upstreamGone = upstreamGone
    }

    init(head: HeadState?) {
        self.init(ahead: head?.ahead ?? 0, behind: head?.behind ?? 0, upstreamGone: head?.upstreamGone ?? false)
    }

    var body: some View {
        HStack(spacing: 5) {
            if upstreamGone {
                Image(systemName: "icloud.slash")
                    .foregroundStyle(tint(StatusColor.modified))
                    .help(String(localized: "The remote branch was deleted"))
            }
            if behind > 0 { count(behind, symbol: "arrow.down", tint: StatusColor.behind) }
            if ahead > 0 { count(ahead, symbol: "arrow.up", tint: StatusColor.ahead) }
        }
        .font(.caption2.monospacedDigit().weight(.semibold))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
    }

    private func count(_ value: Int, symbol: String, tint color: Color) -> some View {
        HStack(spacing: 1) {
            Image(systemName: symbol).font(.system(size: 8, weight: .heavy))
            Text(verbatim: "\(value)")
        }
        .foregroundStyle(tint(color))
    }

    /// No colored text on the accent-colored selection of a focused list.
    private func tint(_ color: Color) -> AnyShapeStyle {
        prominence == .increased ? AnyShapeStyle(.white) : AnyShapeStyle(color)
    }

    private var label: String {
        var parts: [String] = []
        if upstreamGone { parts.append(String(localized: "remote branch deleted")) }
        if behind > 0 { parts.append(String(localized: "\(behind) commits to pull")) }
        if ahead > 0 { parts.append(String(localized: "\(ahead) commits to push")) }
        return parts.joined(separator: ", ")
    }
}

struct RepoContextMenu: View {
    @Environment(AppModel.self) private var model
    let repo: RepoModel

    var body: some View {
        Button(model.isFavorite(repo) ? String(localized: "Remove from Favorites") : String(localized: "Add to Favorites")) {
            model.toggleFavorite(repo)
        }
        Divider()
        Button("Fetch") { Task { await repo.fetch() } }
        Button("Pull") { Task { await repo.pull() } }
            .disabled(!repo.canPull)
        Divider()
        OpenInMenuItems(url: repo.url, repo: repo)
        Divider()
        Button("Hide Repository") { model.hide(repo) }
    }
}

struct OpenInMenuItems: View {
    @Environment(AppModel.self) private var model
    let url: URL
    let repo: RepoModel

    var body: some View {
        Button(String(localized: "Open in \(Openers.appName(Openers.editorURL(settings: model.settings)))")) {
            Openers.openInEditor(url, settings: model.settings)
        }
        Button(String(localized: "Open in \(Openers.appName(Openers.terminalURL(settings: model.settings)))")) {
            Openers.openInTerminal(url, settings: model.settings)
        }
        Button("Show in Finder") { Openers.revealInFinder(url) }
        Button(repo.remoteWeb?.openTitle ?? String(localized: "Open in Browser")) {
            Task { await Openers.openOnWeb(repo, app: model) }
        }
    }
}
