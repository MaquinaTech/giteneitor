import Foundation
import GiteneitorCore
import Observation

/// A file selected in the changes list: the same file can be both staged and unstaged.
struct FileSelection: Hashable {
    let path: String
    let staged: Bool
}

/// Web page of a repository's remote, and its hosting service when it is a known one.
struct RemoteWeb: Equatable {
    let url: URL
    let service: Repository.HostingService?

    /// "Open on GitHub", or "Open in Browser" for other hosts.
    var openTitle: String {
        if let service { String(localized: "Open on \(service.name)") } else { String(localized: "Open in Browser") }
    }
}

/// Live state of a repository and its operations.
@Observable
final class RepoModel: Identifiable {
    let url: URL
    let group: String?
    private(set) var repository: Repository
    weak var app: AppModel?

    private(set) var status: RepoStatus?
    private(set) var branches: [Branch] = []
    /// `branches` was loaded at least once (it may still be empty: a repository without commits).
    private(set) var branchesLoaded = false
    /// Merge, rebase, cherry-pick… stopped half-way.
    private(set) var operation: Repository.Operation?
    /// Operation running now ("Pushing…"), for the UI.
    private(set) var activity: String?
    private(set) var loadError: String?
    /// The remote the repository works with (`Repository.mainRemote()`): the branch's upstream remote, else
    /// `origin`, else the first one. Once known; `nil` without remotes.
    private(set) var mainRemote: String?
    /// The main remote's default branch (`main`, `develop`…), once known.
    private(set) var defaultBranch: String?
    private(set) var remoteWeb: RemoteWeb?
    /// A commit was requested and has not finished (set before anything is awaited, against double submission).
    private(set) var isCommitting = false

    var selection: Set<FileSelection> = [] {
        didSet {
            if selection != oldValue { loadDiff() }
        }
    }
    /// Diff of the selected file, ready to draw.
    private(set) var diff: DiffDocument?
    private(set) var diffError: String?
    private(set) var isLoadingDiff = false
    var commitMessage = ""

    @ObservationIgnored private var refreshTask: Task<Void, Never>?
    @ObservationIgnored private var refreshAgain = false
    @ObservationIgnored private var pendingDiffReload = false
    @ObservationIgnored private var diffTask: Task<Void, Never>?
    @ObservationIgnored private var operationTail: Task<Void, Never>?
    /// Stops the operation running now (`activity`), if any.
    @ObservationIgnored private var cancelRunningOperation: (() -> Void)?
    /// End of the last own operation, to ignore the echo of its changes inside `.git`.
    @ObservationIgnored private var lastOperationEnd = Date.distantPast
    /// Changes arrived while the app was in the background: refresh when it becomes active.
    @ObservationIgnored private(set) var isStale = false
    /// Ignored folders given to the watcher, so that build output does not trigger refreshes.
    @ObservationIgnored private(set) var ignoredDirectories: [String]?
    @ObservationIgnored private var ignoredDirectoriesLoaded = Date.distantPast
    @ObservationIgnored private var ignoredDirectoriesOutdated = false
    @ObservationIgnored private var workingTreeEventPending = false
    @ObservationIgnored private var remoteInfoLoaded = false

    init(discovered: DiscoveredRepo, runner: GitRunner, cachedStatus: RepoStatus? = nil,
         cachedOperation: Repository.Operation? = nil) {
        url = discovered.url
        group = discovered.group
        repository = Repository(url: discovered.url, runner: runner)
        status = cachedStatus
        operation = cachedOperation
    }

    var id: URL { url }
    var name: String { url.lastPathComponent }
    var head: HeadState? { status?.head }
    var currentBranch: String? { status?.head.branch }
    var changeCount: Int { status?.changes.count ?? 0 }
    var isBusy: Bool { activity != nil }
    var isSelected: Bool { app?.selectedRepo === self }
    var hasConflicts: Bool { !(status?.conflicted.isEmpty ?? true) }

    /// Branch name for titles: the branch, "Detached HEAD", or nothing while loading.
    var branchTitle: String {
        guard let status else { return "" }
        return status.head.branch ?? String(localized: "Detached HEAD")
    }

    var isOnProtectedBranch: Bool {
        guard let branch = currentBranch, let app else { return false }
        return app.protected.contains(branch)
    }

    /// Protected branches can be pushed too, after a confirmation (`push()`).
    var canPush: Bool {
        guard let head, head.branch != nil, head.commit != nil, operation == nil else { return false }
        return head.upstream == nil || head.ahead > 0
    }

    /// Without an upstream, or with one whose remote branch was deleted, there is nothing to pull.
    var canPull: Bool {
        guard let head, head.upstream != nil, !head.upstreamGone else { return false }
        return operation == nil
    }

    /// Pushing publishes the branch: it has no upstream, or its remote branch was deleted.
    var pushPublishes: Bool {
        guard let head, head.branch != nil else { return false }
        return head.upstream == nil || head.upstreamGone
    }

    /// Why a commit cannot be made now, if the reason is the repository's state.
    var commitBlockedReason: String? {
        guard let status else { return nil }
        if !status.conflicted.isEmpty { return String(localized: "Resolve \(status.conflicted.count) conflicted files before committing") }
        if let operation, operation != .merge {
            return String(localized: "Finish or abort \(operation.displayName) to commit")
        }
        return nil
    }

    var canCommit: Bool {
        guard let status, !isBusy, !isCommitting, !status.isClean, commitBlockedReason == nil else { return false }
        return !commitMessage.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var canCommitAndPush: Bool {
        canCommit && currentBranch != nil && operation == nil
    }

    /// Something to stage that is not a conflict (conflicts are resolved in the conflict editor).
    var canStageAll: Bool {
        !(status?.unstaged.isEmpty ?? true)
    }

    var canCreatePullRequest: Bool {
        guard currentBranch != nil, head?.upstream != nil, head?.upstreamGone == false, !isOnProtectedBranch else { return false }
        return remoteWeb?.service != nil
    }

    func pullRequestURL(for branch: String) -> URL? {
        remoteWeb.flatMap { Repository.pullRequestURL(web: $0.url, branch: branch) }
    }

    func update(runner: GitRunner) {
        repository = repository.with(runner: runner)
    }

    // MARK: - Reading

    /// Refreshes the status. If a refresh is running, another one follows it.
    /// `reloadDiff` reloads the diff even if the status does not change (e.g. an already modified file was edited).
    func refresh(reloadDiff: Bool = false) {
        if reloadDiff { pendingDiffReload = true }
        guard refreshTask == nil else {
            refreshAgain = true
            return
        }
        refreshTask = Task {
            repeat {
                refreshAgain = false
                await loadStatus()
                // A burst of file events (a build, a dev server) refreshes at most twice a second.
                if refreshAgain { try? await Task.sleep(for: .milliseconds(500)) }
            } while refreshAgain
            refreshTask = nil
        }
    }

    /// Waits for the current refresh (or starts one).
    func refreshNow() async {
        refresh()
        await refreshTask?.value
    }

    /// Refreshes if file events arrived while the app was in the background.
    func refreshIfStale() {
        guard isStale else { return }
        isStale = false
        refresh()
    }

    /// FSEvents notice. `workingTree`: project files changed (not only `.git`); `paths`: changed folders,
    /// relative to the root; `rescan`: events were lost, assume anything changed.
    func filesChanged(workingTree: Bool, paths: Set<String>, rescan: Bool) {
        if rescan || affectsSelectedDiff(workingTree: workingTree, paths: paths) { pendingDiffReload = true }
        if workingTree {
            workingTreeEventPending = true
            if rescan || gitignoreChanged(in: paths) { ignoredDirectoriesOutdated = true }
        }
        // In the background nothing runs: the repository is refreshed when the app becomes active.
        guard app?.isActive ?? true else {
            isStale = true
            return
        }
        // The running operation refreshes when it ends.
        if isBusy { return }
        // Changes inside `.git` right after an own operation are its echo.
        if !workingTree && !rescan && Date.now.timeIntervalSince(lastOperationEnd) < 0.6 { return }
        refresh()
    }

    /// Whether changes in `paths` can change the diff on screen. FSEvents reports folders, not files.
    private func affectsSelectedDiff(workingTree: Bool, paths: Set<String>) -> Bool {
        guard isSelected, selection.count == 1, let item = selection.first else { return false }
        // The staged version only changes with the index, inside `.git`.
        if item.staged { return !workingTree }
        let folder = (item.path as NSString).deletingLastPathComponent
        return paths.contains(folder)
    }

    /// A `.gitignore` in one of the changed folders is newer than the list of ignored folders.
    private func gitignoreChanged(in paths: Set<String>) -> Bool {
        paths.contains { folder in
            let file = folder.isEmpty ? url.appending(path: ".gitignore") : url.appending(path: folder).appending(path: ".gitignore")
            guard let modified = try? file.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate
            else { return false }
            return modified > ignoredDirectoriesLoaded
        }
    }

    private func loadStatus() async {
        let reloadDiff = pendingDiffReload
        pendingDiffReload = false
        let fromWorkingTree = workingTreeEventPending
        workingTreeEventPending = false
        do {
            let newStatus = try await repository.status()
            let newOperation = try await repository.operationInProgress()
            let selectedBefore = selectedEntry(in: status)
            let changed = newStatus != status
            if changed { status = newStatus }
            if newOperation != operation { operation = newOperation }
            if loadError != nil { loadError = nil }
            reconcileSelection(reloadDiff: reloadDiff || selectedEntry(in: status) != selectedBefore)
            // File events that changed nothing come from ignored folders the watcher does not know yet
            // (a new build folder): reload the list, at most every 30 seconds.
            let unknownIgnored = fromWorkingTree && !changed && Date.now.timeIntervalSince(ignoredDirectoriesLoaded) > 30
            if ignoredDirectories == nil || ignoredDirectoriesOutdated || unknownIgnored {
                await loadIgnoredDirectories()
            }
        } catch {
            loadError = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
            if !FileManager.default.fileExists(atPath: url.path) { app?.repositoryVanished(self) }
        }
    }

    private func loadIgnoredDirectories() async {
        ignoredDirectoriesOutdated = false
        ignoredDirectoriesLoaded = .now
        guard let directories = try? await repository.ignoredDirectories() else { return }
        ignoredDirectories = directories
        app?.setIgnoredDirectories(directories, for: url)
    }

    func loadBranches() async {
        if let loaded = try? await repository.branches(), loaded != branches {
            branches = loaded
        }
        if !branchesLoaded { branchesLoaded = true }
    }

    /// Main remote, its web page and its default branch. Loaded once when the repository is first selected.
    func loadRemoteInfo(force: Bool = false) async {
        guard force || !remoteInfoLoaded else { return }
        remoteInfoLoaded = true
        let remoteName = (try? await repository.mainRemote()) ?? nil
        if remoteName != mainRemote { mainRemote = remoteName }
        guard let remoteName else {
            if remoteWeb != nil { remoteWeb = nil }
            if defaultBranch != nil { defaultBranch = nil }
            return
        }
        let web = try? await repository.webURL(remote: remoteName)
        let remote = web.map { RemoteWeb(url: $0, service: Repository.HostingService(webURL: $0)) }
        if remote != remoteWeb { remoteWeb = remote }
        let branch = try? await repository.defaultBranch(remote: remoteName)
        if branch != defaultBranch { defaultBranch = branch }
    }

    /// Branch preselected to merge from and to create branches from: the setting, or the remote's default.
    var mergeSourceBranch: String? {
        let setting = app?.settings.mergeSourceBranch.trimmingCharacters(in: .whitespaces) ?? ""
        return setting.isEmpty ? defaultBranch : setting
    }

    /// `branch` on the main remote (`origin/main`), if the repository has a remote.
    func remoteBranchName(_ branch: String) -> String? {
        mainRemote.map { "\($0)/\(branch)" }
    }

    private func selectedEntry(in status: RepoStatus?) -> FileChange? {
        guard selection.count == 1, let item = selection.first else { return nil }
        return status?.changes.first { $0.path == item.path }
    }

    /// Keeps the selection on files that still exist (following them between "Staged" and "Unstaged")
    /// and reloads the diff.
    private func reconcileSelection(reloadDiff: Bool) {
        guard let status else { return }
        let valid = Set(selection.compactMap { item -> FileSelection? in
            guard let change = status.changes.first(where: { $0.path == item.path }) else { return nil }
            let inStaged = change.staged != nil && !change.isConflicted
            let inUnstaged = change.unstaged != nil || change.isConflicted
            if item.staged ? inStaged : inUnstaged { return item }
            return FileSelection(path: item.path, staged: !item.staged)
        })
        if valid != selection {
            selection = valid
        } else if reloadDiff {
            loadDiff()
        }
    }

    // MARK: - Diff

    var selectedChange: (change: FileChange, staged: Bool)? {
        guard selection.count == 1, let item = selection.first,
              let change = status?.changes.first(where: { $0.path == item.path })
        else { return nil }
        return (change, item.staged)
    }

    /// Called when another repository is selected: the diff is dropped to free memory and is reloaded
    /// when this one is selected again.
    func didDeselect() {
        diffTask?.cancel()
        diffTask = nil
        if diff != nil { diff = nil }
        isLoadingDiff = false
    }

    private func loadDiff() {
        diffTask?.cancel()
        guard isSelected, let selected = selectedChange, !selected.change.isConflicted, !selected.change.isDirectory else {
            diff = nil
            diffError = nil
            isLoadingDiff = false
            return
        }
        // When switching files the loading indicator shows; when reloading the same one the old diff stays.
        let key = DiffDocument.Key(path: selected.change.path, staged: selected.staged)
        if diff?.key != key {
            diff = nil
            isLoadingDiff = true
        }
        let repository = repository
        let previous = diff
        diffTask = Task {
            do {
                let result = try await repository.diff(for: selected.change, staged: selected.staged)
                let document = await DiffDocument.make(result, key: key, reusing: previous)
                guard !Task.isCancelled else { return }
                if document !== diff { diff = document }
                if diffError != nil { diffError = nil }
            } catch {
                guard !Task.isCancelled, !(error is CancellationError) else { return }
                diff = nil
                diffError = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
            }
            isLoadingDiff = false
        }
    }

    // MARK: - Operations

    /// Runs a write operation after the repository's previous ones, and refreshes when it ends.
    func serialized<T: Sendable>(_ label: String, _ operation: @escaping (Repository) async throws -> T) async throws -> T {
        let previous = operationTail
        let task = Task<T, Error> {
            await previous?.value
            await app?.environmentReady()
            activity = label
            let work = Task { try await operation(repository) }
            cancelRunningOperation = { work.cancel() }
            defer {
                activity = nil
                cancelRunningOperation = nil
                lastOperationEnd = .now
            }
            return try await withTaskCancellationHandler { try await work.value } onCancel: { work.cancel() }
        }
        operationTail = Task { _ = try? await task.value }
        let result = await task.result
        await refreshNow()
        lastOperationEnd = .now
        return try result.get()
    }

    /// Stops the running operation: git and everything it started (hooks included) are stopped. Git leaves the
    /// repository as it was before the command, as when it is interrupted in a terminal.
    func cancelOperation() {
        cancelRunningOperation?()
    }

    /// Like `serialized`, but shows the result as a toast. Returns `true` if it succeeded.
    @discardableResult
    func perform(
        _ label: String,
        success: String? = nil,
        quiet: Bool = false,
        _ operation: @escaping (Repository) async throws -> Void
    ) async -> Bool {
        do {
            try await serialized(label, operation)
            if let success, !quiet { app?.toast(success, style: .success) }
            return true
        } catch is CancellationError {
            return false
        } catch {
            if !quiet { app?.report(error, in: self) }
            return false
        }
    }

    /// Stages `paths`. Conflicted files are left out: staging one marks it resolved, markers included.
    func stage(_ paths: [String]) async {
        let conflicted = Set(status?.conflicted.map(\.path) ?? [])
        let paths = paths.filter { !conflicted.contains($0) }
        guard !paths.isEmpty else { return }
        guard await perform(String(localized: "Staging…"), { try await $0.stage(paths) }) else { return }
        selection = Set(selection.map { paths.contains($0.path) ? FileSelection(path: $0.path, staged: true) : $0 })
    }

    func unstage(_ paths: [String]) async {
        let changes = status?.staged.filter { paths.contains($0.path) } ?? []
        guard !changes.isEmpty else { return }
        guard await perform(String(localized: "Unstaging…"), { try await $0.unstage(changes) }) else { return }
        selection = Set(selection.map { paths.contains($0.path) ? FileSelection(path: $0.path, staged: false) : $0 })
    }

    /// Stages everything. With conflicts only the other files are staged: `git add --all` would mark every
    /// conflict as resolved with its markers inside.
    func stageAll() async {
        if let status, !status.conflicted.isEmpty {
            await stage(status.unstaged.map(\.path))
            return
        }
        var leftOut: [String] = []
        await perform(String(localized: "Staging…")) { leftOut = try await $0.stageAll() }
        reportNestedRepositories(leftOut)
    }

    /// "Stage All" and "Commit All" never add a nested repository (e.g. an agent's clone inside the project).
    private func reportNestedRepositories(_ paths: [String]) {
        guard !paths.isEmpty else { return }
        app?.toast(String(localized: "\(paths.count) nested repositories were left out"), style: .info,
                   details: paths.joined(separator: "\n"))
    }

    func unstageAll() async {
        await perform(String(localized: "Unstaging…")) { try await $0.unstageAll() }
    }

    func discard(_ changes: [FileChange]) async {
        await perform(String(localized: "Discarding…")) { try await $0.discard(changes) }
    }

    /// Commits what is staged; with nothing staged, stages everything first (nested repositories excepted).
    /// "Commit and Push" on a protected branch asks for confirmation before committing.
    func commit(andPush: Bool) async {
        guard andPush ? canCommitAndPush : canCommit else { return }
        isCommitting = true
        defer { isCommitting = false }
        if andPush, !(await confirmPushIfProtected()) { return }
        let message = commitMessage
        let stageEverything = status?.staged.isEmpty ?? true
        var leftOut: [String] = []
        let committed = await perform(String(localized: "Committing…"),
                                      success: andPush ? nil : String(localized: "Committed")) { repo in
            if stageEverything { leftOut = try await repo.stageAll() }
            try await repo.commit(message: message)
        }
        reportNestedRepositories(leftOut)
        guard committed else { return }
        app?.settings.remember(commitMessage: message)
        // Text typed while the hooks ran is kept.
        if commitMessage == message { commitMessage = "" }
        if andPush { await push(confirmed: true) }
    }

    /// `false` if the current branch is protected and the user chose not to push to it.
    private func confirmPushIfProtected() async -> Bool {
        guard isOnProtectedBranch, let branch = currentBranch, let app else { return true }
        return await app.confirmPushToProtectedBranch(branch)
    }

    /// Pushes the current branch, or publishes it. A protected branch asks first unless `confirmed`.
    func push(confirmed: Bool = false) async {
        guard canPush else { return }
        if !confirmed, !(await confirmPushIfProtected()) { return }
        guard canPush else { return }
        let publishing = pushPublishes
        let branch = currentBranch
        let label = publishing ? String(localized: "Publishing branch…") : String(localized: "Pushing…")
        guard await perform(label, { try await $0.push() }) else { return }
        if publishing, let branch {
            await loadRemoteInfo()
            if let prURL = pullRequestURL(for: branch) {
                app?.toast(String(localized: "Branch \(branch) published"), style: .success,
                           action: ToastAction(title: String(localized: "Create Pull Request")) { Openers.open(prURL) })
            } else {
                app?.toast(String(localized: "Branch \(branch) published"), style: .success)
            }
        } else {
            app?.toast(String(localized: "Push complete"), style: .success)
        }
        await loadBranches()
    }

    func pull() async {
        guard canPull else { return }
        await perform(String(localized: "Pulling…"), success: String(localized: "Pull complete")) { try await $0.pull() }
        await loadBranches()
    }

    func fetch(quiet: Bool = false) async {
        await perform(String(localized: "Fetching…"), success: String(localized: "Fetch complete"), quiet: quiet) {
            try await $0.fetch()
        }
        await loadBranches()
        if isSelected { await loadRemoteInfo(force: true) }
    }

    /// Fetch for "Fetch All": `false` if it failed (no toast per repository).
    func fetchQuietly() async -> Bool {
        let ok = await perform(String(localized: "Fetching…"), quiet: true) { try await $0.fetch() }
        await loadBranches()
        return ok
    }

    func checkout(_ branch: Branch) async {
        await perform(String(localized: "Switching branch…"), success: String(localized: "Now on \(branch.localName)")) {
            try await $0.checkout(branch)
        }
        await loadBranches()
    }

    func createBranch(_ name: String, from start: String? = nil) async {
        await perform(String(localized: "Creating branch…"), success: String(localized: "Branch \(name) created")) {
            try await $0.createBranch(name, from: start)
        }
        await loadBranches()
    }

    func merge(_ ref: String, fetchFirst: Bool) async {
        let result: Repository.MergeResult?
        do {
            result = try await serialized(String(localized: "Merging…")) { repo in
                if fetchFirst { try await repo.fetch() }
                return try await repo.merge(ref)
            }
        } catch {
            app?.report(error, in: self)
            result = nil
        }
        switch result {
        case .upToDate: app?.toast(String(localized: "Already up to date with \(ref)"), style: .info)
        case .merged: app?.toast(String(localized: "Merged \(ref)"), style: .success)
        case .conflicts(let files):
            app?.toast(String(localized: "\(files.count) files with conflicts"), style: .warning)
            if let first = files.first { selection = [FileSelection(path: first, staged: false)] }
        case nil: break
        }
        await loadBranches()
    }

    func resolve(_ path: String, using side: Repository.ConflictSide) async {
        await perform(String(localized: "Resolving…")) { try await $0.resolve(path, using: side) }
    }

    /// Marks a conflict as resolved, first writing `content` into the file if given. The file is rewritten
    /// in place, so it keeps its permissions (an executable script stays executable).
    func markResolved(_ path: String, content: String? = nil) async {
        let fileURL = url.appending(path: path)
        await perform(String(localized: "Resolving…")) { repo in
            if let content { try await Self.write(content, into: fileURL) }
            try await repo.markResolved([path])
        }
    }

    /// The file still has conflict markers.
    func hasConflictMarkers(_ path: String) async -> Bool {
        guard let text = await Self.read(url.appending(path: path)) else { return false }
        return !ConflictParser.parse(text).blocks.isEmpty
    }

    func abortOperation() async {
        await perform(String(localized: "Aborting…"), success: String(localized: "Aborted")) { try await $0.abortOperation() }
    }

    func continueOperation() async {
        await perform(String(localized: "Continuing…"), success: String(localized: "Done")) { try await $0.continueOperation() }
    }

    @concurrent nonisolated static func read(_ url: URL) async -> String? {
        try? String(contentsOf: url, encoding: .utf8)
    }

    @concurrent nonisolated static func write(_ content: String, into url: URL) async throws {
        let handle = try FileHandle(forWritingTo: url)
        defer { try? handle.close() }
        try handle.truncate(atOffset: 0)
        try handle.write(contentsOf: Data(content.utf8))
    }
}

extension Repository.Operation {
    /// Name with its article, for sentences ("Finish or abort the rebase").
    var displayName: String {
        switch self {
        case .merge: String(localized: "the merge")
        case .rebase: String(localized: "the rebase")
        case .cherryPick: String(localized: "the cherry-pick")
        case .revert: String(localized: "the revert")
        case .applyMailbox: String(localized: "the patch series (git am)")
        }
    }
}
