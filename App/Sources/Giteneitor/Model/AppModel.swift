import AppKit
import Foundation
import GiteneitorCore
import Observation
import SwiftUI

enum SidebarSelection: Hashable {
    case repo(URL)
    case group(String)

    var storageKey: String {
        switch self {
        case .repo(let url): "repo:" + url.path
        case .group(let name): "group:" + name
        }
    }

    init?(storageKey: String) {
        if storageKey.hasPrefix("repo:") {
            self = .repo(URL(fileURLWithPath: String(storageKey.dropFirst(5))))
        } else if storageKey.hasPrefix("group:") {
            self = .group(String(storageKey.dropFirst(6)))
        } else {
            return nil
        }
    }
}

struct RepoGroup: Identifiable {
    let name: String
    let repos: [RepoModel]
    var id: String { name }
}

/// Global state: discovered repositories, selection, preferences and toasts.
@Observable
final class AppModel {
    var settings: AppSettings {
        didSet { settingsChanged(from: oldValue) }
    }
    /// Protected branches, apart from `settings` so that rows do not depend on every preference.
    private(set) var protected: BranchProtection
    private(set) var repos: [RepoModel] = []
    var selection: SidebarSelection? {
        didSet {
            guard selection != oldValue else { return }
            // A sheet opened for one repository must not reappear over the next one.
            isMergeSheetPresented = false
            isBranchPickerPresented = false
            if case .repo(let old) = oldValue { repo(for: old)?.didDeselect() }
            defaults?.set(selection?.storageKey, forKey: Self.lastSelectionKey)
            if let repo = selectedRepo {
                repo.refresh(reloadDiff: true)
                Task { await repo.loadRemoteInfo() }
            }
        }
    }
    private(set) var toasts: [Toast] = []
    var errorDetails: ErrorDetails?
    var isPalettePresented = false
    var isBranchPickerPresented = false
    var isMergeSheetPresented = false
    /// Selected Settings tab.
    var settingsTab = SettingsTab.general
    private(set) var isScanning = false
    /// The main window is the key window: not a sheet, a popover, Settings or the menu bar panel.
    private(set) var isMainWindowKey = false
    /// Width of the changes column (persisted when a drag ends).
    var changesColumnWidth: Double

    /// Repository commands (menus and shortcuts) only act while the main window has the focus, so that a
    /// shortcut typed in a sheet, the palette or Settings never commits or pushes behind it.
    var canRunCommands: Bool {
        isMainWindowKey && !isPalettePresented && !isMergeSheetPresented && !isBranchPickerPresented
    }

    /// The app is frontmost. In the background file events only mark repositories as stale.
    @ObservationIgnored private(set) var isActive = true
    @ObservationIgnored weak var mainWindow: NSWindow? {
        didSet { updateMainWindowKey() }
    }
    @ObservationIgnored private var runner = GitRunner()
    /// Only exists while waiting for the shell environment without a stored one.
    @ObservationIgnored private var environmentTask: Task<Void, Never>?
    @ObservationIgnored private var cachedEnvironment: [String: String]?
    @ObservationIgnored private var watcher: RepoWatcher?
    @ObservationIgnored private var autoFetchTask: Task<Void, Never>?
    @ObservationIgnored private var saveTask: Task<Void, Never>?
    @ObservationIgnored private var cacheTask: Task<Void, Never>?
    @ObservationIgnored private var toastTimers: [UUID: Task<Void, Never>] = [:]
    @ObservationIgnored private var lastFullRefresh = Date.distantPast
    @ObservationIgnored private var lastScan = Date.distantPast
    @ObservationIgnored private var scanGeneration = 0
    @ObservationIgnored private var observers: [NSObjectProtocol] = []

    /// Diagnostic mode (`GITENEITOR_ROOT`): no preferences, cache or `UserDefaults` are written.
    let persistsSettings: Bool
    /// `nil` in diagnostic mode.
    @ObservationIgnored let defaults: UserDefaults?
    private static let lastSelectionKey = "lastSelection"
    private static let columnWidthKey = "changesColumnWidth"

    init() {
        Trace.mark("model created")
        var settings: AppSettings
        // Diagnostics (see DebugSnapshot): GITENEITOR_ROOT=/folder/with/repos shows only those repositories and
        // neither reads nor writes the user's preferences, cache or defaults.
        if let root = ProcessInfo.processInfo.environment["GITENEITOR_ROOT"] {
            settings = AppSettings()
            settings.rootFolders = [root]
            persistsSettings = false
            defaults = nil
            DiagnosticDefaults.restoreAtExit()
        } else {
            settings = SettingsStore.load()
            persistsSettings = true
            defaults = .standard
        }
        self.settings = settings
        protected = settings.protected
        changesColumnWidth = defaults?.object(forKey: Self.columnWidthKey) as? Double ?? 340

        let cache = persistsSettings ? AppCache.load() : nil
        if let environment = cache?.environment {
            cachedEnvironment = environment
            runner = Self.makeRunner(environment: ProcessInfo.processInfo.environment.merging(environment) { _, cached in cached })
        }
        if let cache, cache.roots == settings.rootFolders, cache.hidden == settings.hiddenRepos, !cache.repos.isEmpty {
            // Draw what was seen last time and refresh right away.
            repos = cache.repos.map { entry in
                let model = RepoModel(
                    discovered: DiscoveredRepo(url: URL(fileURLWithPath: entry.path), group: entry.group),
                    runner: runner, cachedStatus: entry.status, cachedOperation: entry.operation
                )
                model.app = self
                return model
            }
            restoreSelection()
            Trace.mark("repos from cache (\(repos.count))")
        }
        Task { await startUp() }
        restartAutoFetch()
        observe()
    }

    private func observe() {
        let center = NotificationCenter.default
        func on(_ name: Notification.Name, _ handler: @escaping @MainActor (AppModel, Notification) -> Void) {
            observers.append(center.addObserver(forName: name, object: nil, queue: .main) { [weak self] note in
                nonisolated(unsafe) let note = note
                MainActor.assumeIsolated {
                    guard let self else { return }
                    handler(self, note)
                }
            })
        }
        on(NSApplication.didBecomeActiveNotification) { model, _ in model.didBecomeActive() }
        on(NSApplication.didResignActiveNotification) { model, _ in model.isActive = false }
        on(NSApplication.willTerminateNotification) { model, _ in model.prepareForTermination() }
        on(NSWindow.didBecomeKeyNotification) { model, _ in model.updateMainWindowKey() }
        on(NSWindow.didResignKeyNotification) { model, _ in model.updateMainWindowKey() }
    }

    /// Deferred to the next turn of the run loop: key-window changes arrive while AppKit and SwiftUI update
    /// windows (opening Settings, closing the window when quitting), and changing state that the menus read
    /// at that moment makes SwiftUI update its scenes re-entrantly until the stack overflows.
    private func updateMainWindowKey() {
        Task { @MainActor [weak self] in
            guard let self else { return }
            let isKey = mainWindow?.isKeyWindow ?? false
            if isMainWindowKey != isKey { isMainWindowKey = isKey }
        }
    }

    /// Launch order: first what is visible (the selected repository), then the rest, and at the end the
    /// expensive work that is not urgent (looking for new repositories and reading the shell environment).
    private func startUp() async {
        if repos.isEmpty {
            await scanRepos(restoreSelection: true)
        } else {
            startWatching()
            if let repo = selectedRepo { Task { await repo.loadRemoteInfo() } }
            await refreshAllNow()
            await scanRepos()
        }
        if cachedEnvironment == nil {
            environmentTask = Task { await loadEnvironment() }
        } else {
            // There is a stored environment: update it without hurry, once the app is idle.
            try? await Task.sleep(for: .seconds(3))
            await loadEnvironment()
        }
    }

    // MARK: - Repositories

    var selectedRepo: RepoModel? {
        guard case .repo(let url) = selection else { return nil }
        return repo(for: url)
    }

    func repo(for url: URL) -> RepoModel? {
        repos.first { $0.url == url }
    }

    var favorites: [RepoModel] {
        settings.favorites.compactMap { path in repos.first { $0.url.path == path } }
    }

    var groups: [RepoGroup] {
        Dictionary(grouping: repos) { $0.group ?? "" }
            .map { RepoGroup(name: $0.key, repos: $0.value) }
            .sorted { ($0.name.isEmpty ? "~" : $0.name.lowercased()) < ($1.name.isEmpty ? "~" : $1.name.lowercased()) }
    }

    func repos(inGroup name: String) -> [RepoModel] {
        repos.filter { ($0.group ?? "") == name }
    }

    func isFavorite(_ repo: RepoModel) -> Bool {
        settings.favorites.contains(repo.url.path)
    }

    func toggleFavorite(_ repo: RepoModel) {
        if isFavorite(repo) {
            settings.favorites.removeAll { $0 == repo.url.path }
        } else {
            settings.favorites.append(repo.url.path)
        }
    }

    func hide(_ repo: RepoModel) {
        settings.hiddenRepos.append(repo.url.path)
        settings.favorites.removeAll { $0 == repo.url.path }
        if selection == .repo(repo.url) { selection = nil }
        Task { await scanRepos() }
    }

    /// Looks for repositories in the root folders. When several scans overlap only the newest one applies
    /// its result, so a scan started before a change (hiding a repository) cannot undo it.
    func scanRepos(restoreSelection: Bool = false) async {
        scanGeneration += 1
        let generation = scanGeneration
        isScanning = true
        lastScan = .now
        let roots = settings.rootFolders.map { URL(fileURLWithPath: $0) }
        let hidden = Set(settings.hiddenRepos)
        let found = await Task.detached(priority: .userInitiated) {
            RepoDiscovery.scan(roots: roots).filter { !hidden.contains($0.url.path) }
        }.value
        guard generation == scanGeneration else { return }
        defer { isScanning = false }

        let existing = Dictionary(repos.map { ($0.url, $0) }, uniquingKeysWith: { first, _ in first })
        var seen = Set<URL>()
        let updated = found.compactMap { discovered -> RepoModel? in
            guard seen.insert(discovered.url).inserted else { return nil }
            if let model = existing[discovered.url], model.group == discovered.group { return model }
            let model = RepoModel(discovered: discovered, runner: runner)
            model.app = self
            return model
        }
        Trace.mark("repos found (\(updated.count))")
        if updated.map(\.url) != repos.map(\.url) || updated.map(\.group) != repos.map(\.group) {
            repos = updated
            startWatching()
        } else if watcher == nil {
            startWatching()
        }

        if restoreSelection { self.restoreSelection() }
        if case .repo(let url) = selection, repo(for: url) == nil { selection = nil }
        // Only the new repositories: the others are up to date and FSEvents watches them.
        await refreshNow(repos.filter { $0.status == nil })
        saveCache()
    }

    /// A repository's folder disappeared: look for repositories again (once at a time).
    func repositoryVanished(_ repo: RepoModel) {
        guard !isScanning else { return }
        Task { await scanRepos() }
    }

    private func restoreSelection() {
        guard selection == nil,
              let key = defaults?.string(forKey: Self.lastSelectionKey),
              let saved = SidebarSelection(storageKey: key)
        else { return }
        switch saved {
        case .repo(let url) where repo(for: url) != nil: selection = saved
        case .group(let name) where !repos(inGroup: name).isEmpty: selection = saved
        default: break
        }
    }

    /// Refreshes every repository, the selected one first and at most 4 git processes at a time.
    func refreshAllNow() async {
        lastFullRefresh = .now
        await refreshNow(repos)
    }

    private func refreshNow(_ list: [RepoModel]) async {
        guard !list.isEmpty else { return }
        let selected = selectedRepo
        let ordered = list.filter { $0 === selected } + list.filter { $0 !== selected }
        await forEachConcurrently(ordered, limit: 4) { repo in
            await repo.refreshNow()
            if repo === selected { Trace.mark("selected repo up to date") }
        }
        Trace.mark("all repos up to date")
    }

    /// Refreshes the repositories that changed while the app was in the background.
    func refreshStaleRepos() {
        for repo in repos { repo.refreshIfStale() }
    }

    /// Back in the app: refresh the visible repository and those with file events while in the background.
    /// Every 10 minutes everything is checked in case an event was lost, and every 5 minutes the root
    /// folders are scanned for new or deleted repositories.
    private func didBecomeActive() {
        isActive = true
        selectedRepo?.refresh(reloadDiff: true)
        refreshStaleRepos()
        if Date.now.timeIntervalSince(lastFullRefresh) > 600 {
            Task { await refreshAllNow() }
        }
        if Date.now.timeIntervalSince(lastScan) > 300 {
            Task { await scanRepos() }
        }
    }

    private func startWatching() {
        watcher?.stop()
        let watcher = RepoWatcher(repos: repos.map(\.url)) { [weak self] changes in
            Task { @MainActor in self?.handle(changes) }
        }
        for repo in repos {
            if let ignored = repo.ignoredDirectories { watcher.setIgnoredDirectories(ignored, for: repo.url) }
        }
        watcher.start()
        self.watcher = watcher
    }

    private func handle(_ changes: RepoWatcher.Changes) {
        for url in changes.repos {
            repo(for: url)?.filesChanged(
                workingTree: changes.workingTree.contains(url),
                paths: changes.paths[url] ?? [],
                rescan: changes.rescan.contains(url)
            )
        }
    }

    func setIgnoredDirectories(_ directories: [String], for url: URL) {
        watcher?.setIgnoredDirectories(directories, for: url)
    }

    // MARK: - Environment

    private func loadEnvironment() async {
        let environment = await ShellEnvironment.load()
        runner = Self.makeRunner(environment: environment)
        for repo in repos { repo.update(runner: runner) }
        cachedEnvironment = ShellEnvironment.persistable(environment)
        environmentTask = nil
        saveCache()
        Trace.mark("shell environment loaded")
    }

    /// Every repository uses the same runner: the `git` found first on the shell's `PATH` (as in a terminal).
    private static func makeRunner(environment: [String: String]) -> GitRunner {
        let runner = GitRunner(executable: GitRunner.executable(searching: environment["PATH"]), environment: environment)
        Trace.mark("git: \(runner.executable.path)")
        return runner
    }

    /// Write operations wait for the shell environment (hooks need its `PATH`).
    /// With an environment stored by the previous session there is nothing to wait for.
    func environmentReady() async {
        await environmentTask?.value
    }

    // MARK: - Cache

    private var cache: AppCache {
        AppCache(
            roots: settings.rootFolders,
            hidden: settings.hiddenRepos,
            repos: repos.map { repo in
                let status = (repo.status?.changes.count ?? 0) <= AppCache.maxCachedChanges ? repo.status : nil
                return AppCache.Repo(path: repo.url.path, group: repo.group, status: status, operation: repo.operation)
            },
            environment: cachedEnvironment
        )
    }

    /// Writes the cache in the background, one write after the other.
    func saveCache() {
        guard persistsSettings else { return }
        let cache = cache
        let previous = cacheTask
        cacheTask = Task.detached(priority: .utility) {
            await previous?.value
            cache.save()
        }
    }

    // MARK: - Quitting

    var busyRepos: [RepoModel] { repos.filter(\.isBusy) }

    /// Waits until no repository has an operation running.
    func waitForOperations() async {
        while !busyRepos.isEmpty {
            try? await Task.sleep(for: .milliseconds(200))
        }
    }

    /// Saves pending preferences and the cache before the process ends.
    private func prepareForTermination() {
        if persistsSettings {
            saveTask?.cancel()
            SettingsStore.save(settings)
            cache.save()
        }
    }

    // MARK: - Auto fetch

    private func restartAutoFetch() {
        autoFetchTask?.cancel()
        let minutes = settings.autoFetchMinutes
        guard minutes > 0 else { return }
        autoFetchTask = Task {
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(minutes * 60))
                guard !Task.isCancelled, NSApp.isActive else { continue }
                await fetchAll(quiet: true)
            }
        }
    }

    func fetchAll(quiet: Bool) async {
        let failures = WorkCursor()
        await forEachConcurrently(repos) { repo in
            if !(await repo.fetchQuietly()) { failures.names.append(repo.name) }
        }
        let failed = failures.names
        guard !quiet else { return }
        if failed.isEmpty {
            toast(String(localized: "Fetched \(repos.count) repositories"), style: .success)
        } else {
            toast(String(localized: "Fetch failed in \(failed.count) repositories"), style: .warning,
                  details: failed.sorted().joined(separator: "\n"))
        }
    }

    // MARK: - Preferences

    private func settingsChanged(from old: AppSettings) {
        saveTask?.cancel()
        if persistsSettings {
            saveTask = Task {
                try? await Task.sleep(for: .milliseconds(400))
                guard !Task.isCancelled else { return }
                SettingsStore.save(settings)
            }
        }
        if old.rootFolders != settings.rootFolders {
            Task { await scanRepos() }
        }
        if old.autoFetchMinutes != settings.autoFetchMinutes {
            restartAutoFetch()
        }
        if old.protectedBranches != settings.protectedBranches {
            protected = settings.protected
        }
    }

    /// Asks for a folder to look for repositories in and adds it to the scanned folders.
    func chooseRootFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.prompt = String(localized: "Add")
        panel.message = String(localized: "Choose a folder that contains your repositories.")
        guard panel.runModal() == .OK, let url = panel.url else { return }
        if !settings.rootFolders.contains(url.path) {
            settings.rootFolders.append(url.path)
        }
    }

    /// Pushing to a protected branch asks first. `true` to go ahead.
    func confirmPushToProtectedBranch(_ branch: String) async -> Bool {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = String(localized: "Push to the protected branch “\(branch)”?")
        alert.informativeText = String(localized: "“\(branch)” is marked as protected in Settings. Changes usually reach it through a pull request.")
        alert.addButton(withTitle: String(localized: "Push"))
        alert.addButton(withTitle: String(localized: "Cancel"))
        let response = if let window = mainWindow, window.isVisible {
            await alert.beginSheetModal(for: window)
        } else {
            alert.runModal()
        }
        return response == .alertFirstButtonReturn
    }

    func saveChangesColumnWidth() {
        defaults?.set(changesColumnWidth, forKey: Self.columnWidthKey)
    }

    /// ⌘+ / ⌘− / ⌘0 for the diff and the conflict editor.
    func adjustCodeFontSize(by step: Double?) {
        let range = AppSettings.codeFontSizes
        let size = step.map { settings.codeFontSize + $0 } ?? AppSettings.defaultCodeFontSize
        settings.codeFontSize = min(max(size, range.lowerBound), range.upperBound)
    }

    // MARK: - Toasts

    func toast(_ message: String, style: Toast.Style, details: String? = nil, action: ToastAction? = nil) {
        let toast = Toast(message: message, style: style, details: details, action: action)
        toasts.append(toast)
        while toasts.count > 3 { dismiss(toasts[0]) }
        scheduleDismissal(of: toast, after: toast.duration)
        AccessibilityNotification.Announcement(message).post()
    }

    private func scheduleDismissal(of toast: Toast, after delay: Duration) {
        toastTimers[toast.id]?.cancel()
        toastTimers[toast.id] = Task {
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            dismiss(toast)
        }
    }

    /// While the pointer is over a toast it stays; when it leaves, it goes away a few seconds later.
    func hold(_ toast: Toast, _ holding: Bool) {
        guard toasts.contains(where: { $0.id == toast.id }) else { return }
        if holding {
            toastTimers[toast.id]?.cancel()
        } else {
            scheduleDismissal(of: toast, after: .seconds(3))
        }
    }

    func dismiss(_ toast: Toast) {
        toastTimers.removeValue(forKey: toast.id)?.cancel()
        toasts.removeAll { $0.id == toast.id }
    }

    func report(_ error: Error, in repo: RepoModel) {
        let gitError = error as? GitError
        let message = gitError?.errorDescription ?? error.localizedDescription
        let details = gitError?.details
        toast("\(repo.name): \(message)", style: .error, details: details?.isEmpty == false ? details : nil)
    }

    func showDetails(of toast: Toast) {
        guard let details = toast.details else { return }
        errorDetails = ErrorDetails(title: toast.message, details: details)
    }
}

struct ErrorDetails: Identifiable {
    let id = UUID()
    let title: String
    let details: String
}

/// Runs `body` for each element, at most `limit` at a time.
///
/// The workers run on the main actor and take turns while they wait for git, so the heavy work
/// (the processes) does run in parallel.
func forEachConcurrently<T: Sendable>(
    _ items: [T], limit: Int = 4, _ body: @escaping @MainActor (T) async -> Void
) async {
    let cursor = WorkCursor()
    let workers = (0..<min(limit, items.count)).map { _ in
        Task { @MainActor in
            while cursor.index < items.count {
                let item = items[cursor.index]
                cursor.index += 1
                await body(item)
            }
        }
    }
    for worker in workers { await worker.value }
}

/// Shared state of the workers of `forEachConcurrently` (they all run on the main actor).
private final class WorkCursor {
    var index = 0
    var names: [String] = []
}

/// Diagnostic mode: AppKit and SwiftUI store window frames and split positions in `UserDefaults` by
/// themselves, some of it while the windows close after `willTerminate`. The app's defaults are put back as
/// they were at launch when the process exits.
private enum DiagnosticDefaults {
    nonisolated(unsafe) private static var domain: String?
    nonisolated(unsafe) private static var atLaunch: [String: Any]?

    static func restoreAtExit() {
        guard let id = Bundle.main.bundleIdentifier else { return }
        domain = id
        atLaunch = UserDefaults.standard.persistentDomain(forName: id)
        atexit {
            guard let domain = DiagnosticDefaults.domain else { return }
            if let atLaunch = DiagnosticDefaults.atLaunch {
                UserDefaults.standard.setPersistentDomain(atLaunch, forName: domain)
            } else {
                UserDefaults.standard.removePersistentDomain(forName: domain)
            }
            UserDefaults.standard.synchronize()
        }
    }
}
