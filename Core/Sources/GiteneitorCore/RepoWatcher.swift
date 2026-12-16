import CoreServices
import Foundation

/// Watches several repositories with FSEvents and reports which ones changed.
///
/// FSEvents groups events for `latency` seconds, so a burst of changes (an `npm install`, a checkout) produces
/// a single notification. There is no polling. Besides each working tree, the watcher follows git folders that
/// live elsewhere (linked worktrees and submodules keep theirs in the main repository's `.git`), so a commit
/// made from a terminal there is noticed too.
public final class RepoWatcher: @unchecked Sendable {
    /// Changed repositories.
    public struct Changes: Sendable, Equatable {
        public var repos: Set<URL> = []
        /// Repositories with changes outside their git folder (project files). The rest only changed inside it
        /// (index, refs…), e.g. because of a git command.
        public var workingTree: Set<URL> = []
        /// Changed folders per repository, relative to its root (`""` is the root itself). FSEvents reports
        /// folders, not files.
        public var paths: [URL: Set<String>] = [:]
        /// Repositories whose events were dropped or coalesced by the system: refresh them completely.
        public var rescan: Set<URL> = []

        public init() {}

        mutating func markAll(_ repos: [URL]) {
            self.repos.formUnion(repos)
            workingTree.formUnion(repos)
            rescan.formUnion(repos)
        }
    }

    public typealias Handler = @Sendable (Changes) -> Void

    /// A watched folder: a working tree or a git folder, and the repositories (as given by the caller) it
    /// belongs to. `prefix` is the real path, as FSEvents reports it (`/private/var/...`).
    struct Root: Sendable {
        let prefix: String
        var repos: [URL]
        let isGitDirectory: Bool
    }

    /// Longest prefixes first, to give each event to the deepest root.
    let roots: [Root]
    private let allRepos: [URL]
    private let latency: CFTimeInterval
    private let handler: Handler
    private let queue = DispatchQueue(label: "giteneitor.watcher")
    // Confined to `queue`.
    private var stream: FSEventStreamRef?
    private var ignoredDirectories: [URL: [String]] = [:]

    /// Folders inside a git folder whose changes never affect what the app shows.
    static let ignoredGitFolders: Set<String> = ["objects", "logs", "lfs"]
    /// Working-tree folders ignored in every repository.
    static let ignoredWorkingTreeFolders: Set<String> = ["node_modules"]

    public init(repos: [URL], latency: TimeInterval = 0.1, handler: @escaping Handler) {
        var roots: [String: Root] = [:]
        func add(_ url: URL, prefix: String, isGitDirectory: Bool) {
            let key = (isGitDirectory ? "g" : "w") + prefix
            roots[key, default: Root(prefix: prefix, repos: [], isGitDirectory: isGitDirectory)].repos.append(url)
        }
        for url in repos {
            let root = Self.realPath(url)
            add(url, prefix: root, isGitDirectory: false)
            let repository = Repository(url: url)
            let gitDir = repository.localGitDirectory().map(Self.realPath) ?? root + "/.git"
            add(url, prefix: gitDir, isGitDirectory: true)
            if let common = repository.localCommonGitDirectory().map(Self.realPath), common != gitDir {
                add(url, prefix: common, isGitDirectory: true)
            }
        }
        self.roots = roots.values.sorted { $0.prefix.count > $1.prefix.count }
        self.allRepos = repos
        self.latency = latency
        self.handler = handler
        queue.setSpecific(key: Self.queueKey, value: ())
    }

    deinit { stop() }

    /// Folders that FSEvents is asked to watch: no folder inside another one.
    var watchedPaths: [String] {
        let prefixes = Set(roots.map(\.prefix)).sorted { $0.count < $1.count }
        var result: [String] = []
        for prefix in prefixes where !result.contains(where: { prefix == $0 || prefix.hasPrefix($0 + "/") }) {
            result.append(prefix)
        }
        return result
    }

    public func start() {
        queue.sync {
            guard stream == nil, !roots.isEmpty else { return }
            var context = FSEventStreamContext(
                version: 0, info: Unmanaged.passUnretained(self).toOpaque(),
                retain: nil, release: nil, copyDescription: nil
            )
            let callback: FSEventStreamCallback = { _, info, count, paths, flags, _ in
                guard let info else { return }
                let watcher = Unmanaged<RepoWatcher>.fromOpaque(info).takeUnretainedValue()
                let array = unsafeBitCast(paths, to: NSArray.self)
                let events = (0..<count).compactMap { index -> (String, FSEventStreamEventFlags)? in
                    (array[index] as? String).map { ($0, flags[index]) }
                }
                watcher.handle(events)
            }
            guard let created = FSEventStreamCreate(
                kCFAllocatorDefault, callback, &context,
                watchedPaths as CFArray,
                FSEventStreamEventId(kFSEventStreamEventIdSinceNow),
                latency,
                FSEventStreamCreateFlags(kFSEventStreamCreateFlagUseCFTypes | kFSEventStreamCreateFlagWatchRoot)
            ) else { return }
            FSEventStreamSetDispatchQueue(created, queue)
            FSEventStreamStart(created)
            stream = created
        }
    }

    public func stop() {
        let stopStream = {
            guard let stream = self.stream else { return }
            FSEventStreamStop(stream)
            FSEventStreamInvalidate(stream)
            FSEventStreamRelease(stream)
            self.stream = nil
        }
        if DispatchQueue.getSpecific(key: Self.queueKey) != nil {
            stopStream()
        } else {
            queue.sync(execute: stopStream)
        }
    }

    /// Working-tree folders of `repo` (relative to its root, e.g. from `Repository.ignoredDirectories()`) whose
    /// changes are not reported. Call it again after `.gitignore` changes.
    public func setIgnoredDirectories(_ directories: [String], for repo: URL) {
        let cleaned = directories.map { $0.hasSuffix("/") ? String($0.dropLast()) : $0 }.filter { !$0.isEmpty }
        queue.async { self.ignoredDirectories[repo] = cleaned }
    }

    private static let queueKey = DispatchSpecificKey<Void>()

    /// Turns FSEvents events into `Changes`. Runs on `queue`.
    func handle(_ events: [(path: String, flags: FSEventStreamEventFlags)]) {
        let changes = changes(for: events)
        if !changes.repos.isEmpty { handler(changes) }
    }

    /// What `handle` would report for `events`, computed on the watcher's queue (for tests).
    func simulate(_ events: [(path: String, flags: FSEventStreamEventFlags)]) -> Changes {
        queue.sync { changes(for: events) }
    }

    private func changes(for events: [(path: String, flags: FSEventStreamEventFlags)]) -> Changes {
        var changes = Changes()
        let dropped = FSEventStreamEventFlags(kFSEventStreamEventFlagUserDropped | kFSEventStreamEventFlagKernelDropped)
        let mustScan = FSEventStreamEventFlags(kFSEventStreamEventFlagMustScanSubDirs | kFSEventStreamEventFlagRootChanged)
        for (rawPath, flags) in events {
            let path = rawPath.count > 1 && rawPath.hasSuffix("/") ? String(rawPath.dropLast()) : rawPath
            if flags & dropped != 0 {
                changes.markAll(allRepos)
                continue
            }
            if flags & mustScan != 0 {
                // Everything at or below `path` (which may be above the roots) must be rescanned.
                let affected = roots.filter { $0.prefix == path || $0.prefix.hasPrefix(path + "/") || path.hasPrefix($0.prefix + "/") }
                changes.markAll(affected.flatMap(\.repos))
                continue
            }
            guard let root = roots.first(where: { path == $0.prefix || path.hasPrefix($0.prefix + "/") }) else { continue }
            let relative = path == root.prefix ? "" : String(path.dropFirst(root.prefix.count + 1))
            let components = relative.split(separator: "/")
            if root.isGitDirectory {
                if let first = components.first, Self.ignoredGitFolders.contains(String(first)) { continue }
                changes.repos.formUnion(root.repos)
                continue
            }
            if components.contains(where: { Self.ignoredWorkingTreeFolders.contains(String($0)) }) { continue }
            for repo in root.repos {
                let ignored = ignoredDirectories[repo] ?? []
                if ignored.contains(where: { relative == $0 || relative.hasPrefix($0 + "/") }) { continue }
                changes.repos.insert(repo)
                changes.workingTree.insert(repo)
                changes.paths[repo, default: []].insert(relative)
            }
        }
        return changes
    }

    static func realPath(_ url: URL) -> String {
        guard let resolved = realpath(url.path, nil) else { return url.standardizedFileURL.path }
        defer { free(resolved) }
        return String(cString: resolved)
    }
}
