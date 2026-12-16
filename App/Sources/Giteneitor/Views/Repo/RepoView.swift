import GiteneitorCore
import SwiftUI

struct RepoView: View {
    @Environment(AppModel.self) private var model
    let repo: RepoModel

    var body: some View {
        @Bindable var model = model
        Group {
            if let error = repo.loadError, repo.status == nil || !FileManager.default.fileExists(atPath: repo.url.path) {
                ContentUnavailableView {
                    Label("Couldn't Read the Repository", systemImage: "exclamationmark.triangle")
                } description: {
                    Text(error)
                } actions: {
                    Button("Try Again") { repo.refresh(reloadDiff: true) }
                    Button("Show in Finder") { Openers.revealInFinder(repo.url) }
                }
            } else if repo.status == nil {
                ProgressView().controlSize(.small).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if repo.status?.isClean == true && repo.operation == nil {
                CleanRepoView(repo: repo)
            } else {
                ChangesSplit(repo: repo)
            }
        }
        .navigationTitle(repo.name)
        // The branch is in the toolbar; the subtitle says where the repository is.
        .navigationSubtitle(repo.group ?? "")
        .toolbar { RepoToolbar(repo: repo) }
        .sheet(isPresented: $model.isMergeSheetPresented) {
            MergeSheet(repo: repo)
        }
    }
}

/// Changes list + diff. In wide windows they sit side by side with a draggable divider;
/// in narrow ones they are stacked.
private struct ChangesSplit: View {
    @Environment(AppModel.self) private var model
    let repo: RepoModel
    @ViewLocalState private var dragStart: Double?

    private static let minColumn = 260.0
    private static let minDetail = 340.0

    var body: some View {
        GeometryReader { proxy in
            let total = proxy.size.width
            if total >= Self.minColumn + Self.minDetail {
                let width = min(max(model.changesColumnWidth, Self.minColumn), total - Self.minDetail)
                HStack(spacing: 0) {
                    changesColumn
                        .frame(width: width)
                    divider(total: total, width: width)
                    DetailPane(repo: repo)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            } else {
                // Narrow: list on top, diff in the middle and a compact commit box below, full width. With a
                // file open the list gives it room; while conflicts remain nothing can be committed, so the
                // commit box leaves its room to the conflict editor (the banner says what to do).
                VStack(spacing: 0) {
                    if repo.operation != nil {
                        OperationBanner(repo: repo)
                    }
                    ChangesListView(repo: repo)
                        .frame(height: max(110, proxy.size.height * (repo.selection.isEmpty ? 0.4 : 0.28)))
                    Divider()
                    DetailPane(repo: repo)
                    if !repo.hasConflicts {
                        Divider()
                        CommitBox(repo: repo, compact: true)
                    }
                }
            }
        }
    }

    private var changesColumn: some View {
        VStack(spacing: 0) {
            if repo.operation != nil {
                OperationBanner(repo: repo)
            }
            ChangesListView(repo: repo)
            Divider()
            CommitBox(repo: repo)
        }
    }

    private func divider(total: Double, width: Double) -> some View {
        Rectangle()
            .fill(Color(nsColor: .separatorColor))
            .frame(width: 1)
            .overlay {
                Color.clear
                    .frame(width: 8)
                    .contentShape(Rectangle())
                    .pointerStyle(.columnResize)
                    .gesture(
                        DragGesture(minimumDistance: 1)
                            .onChanged { value in
                                let start = dragStart ?? width
                                dragStart = start
                                model.changesColumnWidth = min(max(start + value.translation.width, Self.minColumn),
                                                               total - Self.minDetail)
                            }
                            .onEnded { _ in
                                dragStart = nil
                                model.saveChangesColumnWidth()
                            }
                    )
            }
            .accessibilityHidden(true)
    }
}

/// Right pane: diff, conflict editor or a hint.
private struct DetailPane: View {
    let repo: RepoModel

    var body: some View {
        if let selected = repo.selectedChange {
            if selected.change.isConflicted {
                ConflictEditorView(repo: repo, change: selected.change)
                    .id(selected.change.path)
            } else if selected.change.isDirectory {
                ContentUnavailableView("Folder With Its Own Repository", systemImage: "folder.badge.gearshape",
                                       description: Text("Git doesn't track the files of another repository inside this one. Add the folder to .gitignore or as a submodule."))
            } else {
                DiffView(repo: repo, change: selected.change, staged: selected.staged)
            }
        } else if repo.selection.count > 1 {
            ContentUnavailableView(String(localized: "\(repo.selection.count) files selected"), systemImage: "doc.on.doc",
                                   description: Text("Space stages or unstages them. Right-click for more actions."))
        } else {
            ContentUnavailableView("Select a File", systemImage: "doc.text.magnifyingglass",
                                   description: Text("Space stages or unstages the file. So does a double-click."))
        }
    }
}

/// Repository without changes: the branch's state and the useful actions in a single view.
private struct CleanRepoView: View {
    @Environment(AppModel.self) private var model
    let repo: RepoModel

    var body: some View {
        let head = repo.head ?? HeadState()
        ScrollView {
            VStack(spacing: 20) {
                Image(systemName: icon(head))
                    .font(.system(size: 30, weight: .medium))
                    .foregroundStyle(tint(head))
                    .frame(width: 72, height: 72)
                    .background(tint(head).opacity(0.12), in: Circle())
                    .accessibilityHidden(true)

                VStack(spacing: 6) {
                    Text(title(head)).font(.title2.weight(.semibold))
                        .accessibilityAddTraits(.isHeader)
                    Text(subtitle(head))
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                }

                HStack(spacing: 8) {
                    StatPill(icon: repo.isOnProtectedBranch ? "lock.fill"
                                 : head.branch == nil ? "smallcircle.filled.circle" : "arrow.triangle.branch",
                             text: repo.branchTitle,
                             accessibility: repo.isOnProtectedBranch
                                 ? String(localized: "Protected branch \(repo.branchTitle)")
                                 : String(localized: "Branch \(repo.branchTitle)"))
                    if let upstream = head.upstream {
                        StatPill(icon: head.upstreamGone ? "icloud.slash" : "cloud", text: upstream,
                                 accessibility: head.upstreamGone ? String(localized: "Tracks \(upstream), deleted on the remote")
                                                                  : String(localized: "Tracks \(upstream)"))
                    }
                    if head.behind > 0 || head.ahead > 0 {
                        SyncBadge(head: head)
                            .font(.callout)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 5)
                            .background(.quaternary.opacity(0.6), in: Capsule())
                    }
                }

                actions(head)
                    .padding(.top, 4)
            }
            .frame(maxWidth: 520)
            .padding(32)
            .frame(maxWidth: .infinity, minHeight: 420)
        }
        .scrollBounceBehavior(.basedOnSize)
    }

    @ViewBuilder
    private func actions(_ head: HeadState) -> some View {
        HStack(spacing: 10) {
            if head.behind > 0, repo.canPull {
                Button { Task { await repo.pull() } } label: {
                    Label(String(localized: "Pull \(head.behind)"), systemImage: "arrow.down")
                }
                .buttonStyle(.borderedProminent)
            }
            if repo.canPush {
                Button { Task { await repo.push() } } label: {
                    Label(repo.pushPublishes ? String(localized: "Publish Branch") : String(localized: "Push \(head.ahead)"),
                          systemImage: "arrow.up")
                }
                .buttonStyle(.borderedProminent)
            }
            if head.commit != nil {
                Button { model.isMergeSheetPresented = true } label: {
                    Label("Merge Branch…", systemImage: "arrow.triangle.merge")
                }
            }
            if let branch = head.branch, repo.canCreatePullRequest, let url = repo.pullRequestURL(for: branch) {
                Button { Openers.open(url) } label: {
                    Label("Create Pull Request", systemImage: "arrow.triangle.pull")
                }
            }
        }
        .controlSize(.large)
        .disabled(repo.isBusy)
    }

    private func icon(_ head: HeadState) -> String {
        if head.commit == nil { return "sparkles" }
        if head.upstreamGone { return "icloud.slash" }
        if head.behind > 0 && head.ahead > 0 { return "arrow.up.arrow.down" }
        if head.behind > 0 { return "arrow.down" }
        if head.ahead > 0 || (head.upstream == nil && head.branch != nil) { return "arrow.up" }
        if head.branch == nil { return "smallcircle.filled.circle" }
        return "checkmark"
    }

    private func tint(_ head: HeadState) -> Color {
        if head.commit == nil { return .accentColor }
        if head.upstreamGone { return StatusColor.modified }
        if head.behind > 0 { return StatusColor.behind }
        if head.ahead > 0 || (head.upstream == nil && head.branch != nil) { return StatusColor.ahead }
        if head.branch == nil { return .secondary }
        return StatusColor.added
    }

    private func title(_ head: HeadState) -> String {
        if head.commit == nil { return String(localized: "No Commits Yet") }
        if head.upstreamGone { return String(localized: "Remote Branch Deleted") }
        if head.behind > 0 && head.ahead > 0 { return String(localized: "Branches Have Diverged") }
        if head.behind > 0 { return String(localized: "New Changes on the Remote") }
        if head.ahead > 0 { return String(localized: "Commits Ready to Push") }
        if head.upstream == nil && head.branch != nil { return String(localized: "Unpublished Branch") }
        if head.branch == nil { return String(localized: "Detached HEAD") }
        return String(localized: "All Clean")
    }

    private func subtitle(_ head: HeadState) -> String {
        if head.commit == nil { return String(localized: "Create files and make the first commit.") }
        if head.upstreamGone {
            return head.ahead > 0
                ? String(localized: "Its remote branch was deleted, for example after its pull request was merged. \(head.ahead) commits are on no remote branch: push to publish the branch again, or switch to another branch.")
                : String(localized: "Its remote branch was deleted, for example after its pull request was merged. Switch to another branch to go on.")
        }
        if head.behind > 0 && head.ahead > 0 {
            return String(localized: "You have \(head.ahead) commits to push and the remote has \(head.behind) you don't have. Pull first.")
        }
        if head.behind > 0 { return String(localized: "The remote has \(head.behind) commits you don't have.") }
        if head.ahead > 0 {
            return repo.isOnProtectedBranch
                ? String(localized: "You have \(head.ahead) commits on a protected branch. Push them through a feature branch.")
                : String(localized: "You have \(head.ahead) commits to push.")
        }
        if head.upstream == nil && head.branch != nil { return String(localized: "Publish it to be able to open a pull request.") }
        if head.branch == nil { return String(localized: "No branch is checked out. Switch to a branch to commit on it.") }
        return String(localized: "No local changes and up to date with the remote.")
    }
}

private struct StatPill: View {
    let icon: String
    let text: String
    let accessibility: String

    var body: some View {
        Label(text, systemImage: icon)
            .font(.callout)
            .lineLimit(1)
            .truncationMode(.middle)
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(.quaternary.opacity(0.6), in: Capsule())
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(accessibility)
    }
}

struct RepoToolbar: ToolbarContent {
    @Environment(AppModel.self) private var model
    let repo: RepoModel

    var body: some ToolbarContent {
        @Bindable var model = model

        ToolbarItem(placement: .status) {
            if let activity = repo.activity {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(activity)
                        .font(.callout)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                    Button {
                        repo.cancelOperation()
                    } label: {
                        Image(systemName: "stop.circle.fill")
                            .font(.body)
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.borderless)
                    .help("Stop git and everything it started")
                    .accessibilityLabel("Stop")
                }
                .padding(.leading, 10)
                .padding(.trailing, 6)
                .accessibilityElement(children: .contain)
            }
        }
        .preferredVisibility(.high)

        ToolbarItem(placement: .primaryAction) {
            Button {
                model.isBranchPickerPresented.toggle()
            } label: {
                Label {
                    // Long branch names are cut in the middle, so that the sync buttons keep their room.
                    Text(repo.branchTitle)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .frame(maxWidth: 190)
                } icon: {
                    Image(systemName: repo.isOnProtectedBranch ? "lock.fill" : "arrow.triangle.branch")
                }
                .labelStyle(.titleAndIcon)
            }
            .help("Switch Branch (⌘B)")
            .accessibilityLabel(String(localized: "Branch \(repo.branchTitle)"))
            .accessibilityHint("Switch or create a branch")
            .popover(isPresented: $model.isBranchPickerPresented, arrowEdge: .bottom) {
                BranchPicker(repo: repo)
            }
        }
        .preferredVisibility(.high)

        ToolbarSpacer(.fixed, placement: .primaryAction)

        ToolbarItemGroup(placement: .primaryAction) {
            Button {
                Task { await repo.fetch() }
            } label: {
                Label("Fetch", systemImage: "arrow.trianglehead.2.clockwise")
            }
            .help("Fetch (⌥⌘F)")
            .disabled(repo.isBusy)

            Button {
                Task { await repo.pull() }
            } label: {
                Label(pullTitle, systemImage: "arrow.down")
                    .labelStyle(CountLabelStyle(showTitle: (repo.head?.behind ?? 0) > 0))
            }
            .help("Pull (⇧⌘L)")
            .disabled(repo.isBusy || !repo.canPull)

            Button {
                Task { await repo.push() }
            } label: {
                Label(pushTitle, systemImage: "arrow.up")
                    .labelStyle(CountLabelStyle(showTitle: repo.canPush))
            }
            .help(repo.isOnProtectedBranch
                  ? String(localized: "Protected branch: pushing asks for confirmation")
                  : String(localized: "Push (⇧⌘P)"))
            .disabled(repo.isBusy || !repo.canPush)
        }
        .preferredVisibility(.high)

        ToolbarSpacer(.fixed, placement: .primaryAction)

        ToolbarItem(placement: .primaryAction) {
            Menu {
                Button("Merge Branch…") { model.isMergeSheetPresented = true }
                    .disabled(repo.isBusy || repo.operation != nil)
                if let branch = repo.currentBranch, repo.canCreatePullRequest, let url = repo.pullRequestURL(for: branch) {
                    Button("Create Pull Request") { Openers.open(url) }
                }
                Divider()
                OpenInMenuItems(url: repo.url, repo: repo)
            } label: {
                Label("More", systemImage: "ellipsis")
            }
            .menuIndicator(.hidden)
        }
        .preferredVisibility(.low)
    }

    private var pullTitle: String {
        let behind = repo.head?.behind ?? 0
        return behind > 0 ? String(localized: "Pull \(behind)") : String(localized: "Pull")
    }

    private var pushTitle: String {
        guard let head = repo.head else { return String(localized: "Push") }
        if repo.pushPublishes { return String(localized: "Publish") }
        return head.ahead > 0 ? String(localized: "Push \(head.ahead)") : String(localized: "Push")
    }
}

/// Shows the title next to the icon only when something is pending ("Push 2"). The title is always kept
/// for VoiceOver.
private struct CountLabelStyle: LabelStyle {
    let showTitle: Bool

    func makeBody(configuration: Configuration) -> some View {
        if showTitle {
            HStack(spacing: 4) {
                configuration.icon
                configuration.title.monospacedDigit()
            }
        } else {
            Label(configuration).labelStyle(.iconOnly)
        }
    }
}

/// Merge, rebase, cherry-pick… in progress: what is left and how to continue or abort.
struct OperationBanner: View {
    let repo: RepoModel
    @ViewLocalState private var confirmAbort = false

    var body: some View {
        let conflicts = repo.status?.conflicted.count ?? 0
        let operation = repo.operation ?? .merge
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: conflicts > 0 ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                    .font(.title3)
                    .foregroundStyle(conflicts > 0 ? StatusColor.conflict : StatusColor.added)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 1) {
                    Text(title(operation)).font(.callout.weight(.semibold))
                    Text(conflicts > 0 ? String(localized: "\(conflicts) conflicts to resolve") : String(localized: "Conflicts resolved"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            .accessibilityElement(children: .combine)
            HStack {
                Button("Abort…") { confirmAbort = true }
                Spacer()
                Button(continueTitle(operation)) { Task { await repo.continueOperation() } }
                    .prominentButton(enabled: conflicts == 0 && !repo.isBusy)
            }
            .controlSize(.small)
        }
        .padding(12)
        // Only behind the banner: not extended under the toolbar's glass.
        .background((conflicts > 0 ? StatusColor.conflict : StatusColor.added).opacity(0.08), ignoresSafeAreaEdges: [])
        .overlay(alignment: .bottom) { Divider() }
        .confirmationDialog(String(localized: "Abort \(operation.displayName)?"), isPresented: $confirmAbort) {
            Button(String(localized: "Abort \(operation.displayName)"), role: .destructive) {
                Task { await repo.abortOperation() }
            }
        } message: {
            Text("The branch goes back to how it was before it started. Conflict resolutions made so far are lost.")
        }
    }

    private func title(_ operation: Repository.Operation) -> String {
        switch operation {
        case .merge: String(localized: "Merge in Progress")
        case .rebase: String(localized: "Rebase in Progress")
        case .cherryPick: String(localized: "Cherry-Pick in Progress")
        case .revert: String(localized: "Revert in Progress")
        case .applyMailbox: String(localized: "Applying Patches (git am)")
        }
    }

    private func continueTitle(_ operation: Repository.Operation) -> String {
        switch operation {
        case .merge: String(localized: "Complete Merge")
        case .rebase: String(localized: "Continue Rebase")
        case .cherryPick: String(localized: "Continue Cherry-Pick")
        case .revert: String(localized: "Continue Revert")
        case .applyMailbox: String(localized: "Continue")
        }
    }
}

/// Which toolbar items stay when the window is too narrow for all of them.
enum ToolbarPriority { case high, low }

extension ToolbarContent {
    /// `visibilityPriority` where it exists (the macOS 27 SDK, on macOS 27); elsewhere the system's order.
    ///
    /// The SDK check is SwiftUI's module version: 7.x in the macOS 26 SDKs, which don't declare
    /// `visibilityPriority`, and 8.x from the macOS 27 SDK on. It is false on CI's Xcode 26 (Swift 6.3) and also
    /// when Swift 6.4 builds against a macOS 26 SDK (`GITENEITOR_SDK`), where `#if compiler(>=6.4)` would not be.
    @ToolbarContentBuilder
    func preferredVisibility(_ priority: ToolbarPriority) -> some ToolbarContent {
        #if canImport(SwiftUI, _version: 8.0)
        if #available(macOS 27, *) {
            visibilityPriority(priority == .high ? .high : .low)
        } else {
            self
        }
        #else
        self
        #endif
    }
}
