import Foundation

/// High-level git operations on a repository.
public struct Repository: Sendable, Hashable, Identifiable {
    public let url: URL
    public let runner: GitRunner

    public var id: URL { url }
    public var name: String { url.lastPathComponent }

    public init(url: URL, runner: GitRunner = GitRunner()) {
        self.url = url.standardizedFileURL
        self.runner = runner
    }

    public static func == (lhs: Repository, rhs: Repository) -> Bool { lhs.url == rhs.url }
    public func hash(into hasher: inout Hasher) { hasher.combine(url) }

    /// Fetch and pull are stopped after this long without any output. Long transfers that keep making progress
    /// (big fetches, LFS downloads) are never cut.
    public static let networkTimeout: Duration = .seconds(120)

    /// Push is stopped after this long without any output: a `pre-push` hook may run tests or a type check without
    /// printing anything for minutes. It can always be cancelled before.
    public static let pushTimeout: Duration = .seconds(15 * 60)

    /// Diffs larger than this are not loaded (`FileDiff.isTooLarge`).
    public static let maxDiffBytes = 4_000_000

    /// For commands that take file paths: names such as `app/[id]/page.tsx` or `:memo.txt` are paths, not
    /// globs or pathspec magic.
    static let literalPaths = ["--literal-pathspecs"]

    @discardableResult
    func git(
        _ arguments: [String], options: [String] = [], input: Data? = nil, allowFailure: Bool = false,
        idleTimeout: Duration? = nil, maxOutputBytes: Int? = nil
    ) async throws -> GitOutput {
        let monitor = await FSMonitorPolicy.shared.options(for: self)
        return try await runner.run(
            arguments, options: monitor + options, in: url, input: input, allowFailure: allowFailure,
            idleTimeout: idleTimeout, maxOutputBytes: maxOutputBytes
        )
    }

    /// The same repository with another `GitRunner` (e.g. once the shell environment is loaded).
    public func with(runner: GitRunner) -> Repository {
        Repository(url: url, runner: runner)
    }

    // MARK: - Reading

    /// Which untracked files `status` lists.
    public enum UntrackedFiles: String, Sendable {
        /// Every untracked file, also inside untracked folders.
        case all
        /// Untracked folders as a single entry: much cheaper with large untracked trees.
        case normal
        /// None.
        case no
    }

    public func status(untrackedFiles: UntrackedFiles = .all) async throws -> RepoStatus {
        let output = try await git([
            "status", "--porcelain=v2", "--branch", "-z", "--untracked-files=\(untrackedFiles.rawValue)",
        ])
        let status = StatusParser.parse(output.stdout)
        guard status.head.upstreamGone, status.head.commit != nil else { return status }
        // Without its remote branch there is nothing to compare with: count the commits that no remote branch has.
        var head = status.head
        let count = try await git(["rev-list", "--count", "HEAD", "--not", "--remotes"], allowFailure: true)
        head.ahead = Int(count.text.trimmingCharacters(in: .whitespacesAndNewlines)) ?? 0
        return RepoStatus(head: head, changes: status.changes)
    }

    /// Local and remote branches, most recent first.
    public func branches() async throws -> [Branch] {
        let output = try await git([
            "for-each-ref", "--sort=-committerdate", "--format=\(BranchParser.format)",
            "refs/heads", "refs/remotes",
        ])
        return BranchParser.parse(output.text)
    }

    /// Diff of one file. `staged` chooses between the index and the working tree.
    ///
    /// `nil` for conflicted files (use `ConflictParser`) and untracked folders. Diffs larger than `maxBytes`
    /// come back with `isTooLarge` and no hunks. Text conversion filters (`diff.*.textconv`) are not run.
    public func diff(
        for change: FileChange, staged: Bool, contextLines: Int = 3, maxBytes: Int = Repository.maxDiffBytes
    ) async throws -> FileDiff? {
        if change.isConflicted || change.isDirectory { return nil }
        var arguments = [
            "diff", "--no-ext-diff", "--no-textconv", "--no-color", "-U\(contextLines)",
            "--src-prefix=a/", "--dst-prefix=b/", "--find-renames",
        ]
        let untracked = change.isUntracked && !staged
        if untracked {
            // A new file is all added lines: it is read directly, without running git.
            let fileURL = url.appending(path: change.path)
            if let size = Self.regularFileSize(fileURL), size > maxBytes {
                return FileDiff(newPath: change.path, isTooLarge: true)
            }
            if let local = Self.untrackedDiff(of: fileURL, path: change.path, maxBytes: maxBytes) { return local }
            arguments += ["--no-index", "--", "/dev/null", change.path]
        } else {
            if staged { arguments.append("--cached") }
            arguments.append("--")
            if let original = change.originalPath { arguments.append(original) }
            arguments.append(change.path)
        }
        // `--no-index` exits with 1 when there are differences.
        let output = try await git(
            arguments, options: untracked ? [] : Self.literalPaths, allowFailure: untracked, maxOutputBytes: maxBytes
        )
        if output.truncated {
            return FileDiff(oldPath: change.originalPath ?? change.path, newPath: change.path, isTooLarge: true)
        }
        return DiffParser.parse(output.stdout).first
    }

    static func regularFileSize(_ fileURL: URL) -> Int? {
        guard let values = try? fileURL.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey]),
              values.isRegularFile == true
        else { return nil }
        return values.fileSize
    }

    /// Diff of an untracked file read from disk. `nil` if it is not a regular file or is larger than `maxBytes`
    /// (git is used then).
    static func untrackedDiff(of fileURL: URL, path: String, maxBytes: Int = 2_000_000) -> FileDiff? {
        guard let size = regularFileSize(fileURL), size <= maxBytes,
              let data = try? Data(contentsOf: fileURL)
        else { return nil }
        if data.prefix(8000).contains(0) { return FileDiff(newPath: path, isBinary: true) }
        guard !data.isEmpty else { return FileDiff(newPath: path) }

        // Split by bytes: in `String`, "\r\n" is a single character.
        var lines = data.split(separator: 10, omittingEmptySubsequences: false).map { line in
            String(decoding: line.last == 13 ? line.dropLast() : line, as: UTF8.self)
        }
        let endsWithNewline = data.last == 10
        if endsWithNewline { lines.removeLast() }
        var diffLines = lines.enumerated().map { index, line in
            DiffLine(kind: .added, text: line, oldNumber: nil, newNumber: index + 1)
        }
        if !endsWithNewline {
            diffLines.append(DiffLine(kind: .noNewline, text: "\\ No newline at end of file", oldNumber: nil, newNumber: nil))
        }
        let hunk = DiffHunk(
            header: "@@ -0,0 +1\(lines.count == 1 ? "" : ",\(lines.count)") @@",
            oldStart: 0, oldCount: 0, newStart: 1, newCount: lines.count, lines: diffLines
        )
        return FileDiff(oldPath: nil, newPath: path, hunks: [hunk])
    }

    /// Absolute path of the `.git` folder (also for linked worktrees).
    public func gitDirectory() async throws -> URL {
        let output = try await git(["rev-parse", "--absolute-git-dir"])
        return URL(fileURLWithPath: output.text.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    /// The `.git` folder read from disk, without running git. In linked worktrees and submodules `.git` is a
    /// `gitdir: <path>` file. `nil` if it cannot be resolved that way.
    public func localGitDirectory() -> URL? {
        let dotGit = url.appending(path: ".git")
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: dotGit.path, isDirectory: &isDirectory) else { return nil }
        if isDirectory.boolValue { return dotGit }
        guard let content = try? String(contentsOf: dotGit, encoding: .utf8),
              let line = content.split(separator: "\n").first, line.hasPrefix("gitdir:")
        else { return nil }
        let path = line.dropFirst("gitdir:".count).trimmingCharacters(in: .whitespacesAndNewlines)
        return Self.resolve(path, against: url)
    }

    /// The folder with the objects, refs and config shared by all worktrees of the repository
    /// (`<gitdir>/commondir`), read from disk. Equal to `localGitDirectory()` outside linked worktrees.
    public func localCommonGitDirectory() -> URL? {
        guard let gitDir = localGitDirectory() else { return nil }
        guard let content = try? String(contentsOf: gitDir.appending(path: "commondir"), encoding: .utf8) else {
            return gitDir
        }
        let path = content.trimmingCharacters(in: .whitespacesAndNewlines)
        return path.isEmpty ? gitDir : Self.resolve(path, against: gitDir)
    }

    /// Resolves an absolute or relative path the way git does, whether or not `base` ends with a slash.
    static func resolve(_ path: String, against base: URL) -> URL {
        path.hasPrefix("/")
            ? URL(fileURLWithPath: path).standardizedFileURL
            : base.appending(path: path).standardizedFileURL
    }

    /// Current branch name, read from `HEAD` without running git when possible. `nil` when detached.
    func currentBranchName() async throws -> String? {
        if let gitDir = localGitDirectory(),
           let head = try? String(contentsOf: gitDir.appending(path: "HEAD"), encoding: .utf8) {
            let value = head.trimmingCharacters(in: .whitespacesAndNewlines)
            if let ref = value.after("ref: refs/heads/"), ref != ".invalid" { return String(ref) }
            if !value.hasPrefix("ref:") { return nil }  // Detached: a commit hash.
        }
        // Other ref backends (reftable) keep a placeholder in `HEAD`.
        let output = try await git(["symbolic-ref", "--quiet", "--short", "HEAD"], allowFailure: true)
        let name = output.text.trimmingCharacters(in: .whitespacesAndNewlines)
        return output.exitCode == 0 && !name.isEmpty ? name : nil
    }

    public func remotes() async throws -> [String] {
        try await git(["remote"]).text.split(separator: "\n").map(String.init)
    }

    /// The remote the repository works with: the current branch's upstream remote, else `origin`, else the first
    /// one. `nil` without remotes. Used for the default branch, the web page and a branch's first push.
    public func mainRemote() async throws -> String? {
        let remotes = try await remotes()
        guard !remotes.isEmpty else { return nil }
        var upstreamRemote: String?
        if let branch = try await currentBranchName() { upstreamRemote = try await upstream(of: branch)?.remote }
        return Self.mainRemote(upstreamRemote: upstreamRemote, remotes: remotes)
    }

    static func mainRemote(upstreamRemote: String?, remotes: [String]) -> String? {
        if let upstreamRemote, remotes.contains(upstreamRemote) { return upstreamRemote }
        return remotes.contains("origin") ? "origin" : remotes.first
    }

    /// The remote's default branch (`main`, `develop`…), from `refs/remotes/<remote>/HEAD`. Without it,
    /// `main` or `master` if one exists on the remote or locally; otherwise `nil`.
    public func defaultBranch(remote: String = "origin") async throws -> String? {
        let head = try await git(["symbolic-ref", "--quiet", "--short", "refs/remotes/\(remote)/HEAD"], allowFailure: true)
        let target = head.text.trimmingCharacters(in: .whitespacesAndNewlines)
        if head.exitCode == 0, let name = target.after("\(remote)/"), !name.isEmpty { return String(name) }

        let candidates = ["main", "master"]
        let patterns = candidates.map { "refs/remotes/\(remote)/\($0)" } + candidates.map { "refs/heads/\($0)" }
        let refs = Set(try await git(["for-each-ref", "--format=%(refname)"] + patterns).text.split(separator: "\n"))
        return candidates.first { refs.contains(Substring("refs/remotes/\(remote)/\($0)")) }
            ?? candidates.first { refs.contains(Substring("refs/heads/\($0)")) }
    }

    /// `https` web address of the repository (GitHub, Bitbucket…), derived from the remote. SSH host aliases
    /// (`Host github-work` in `~/.ssh/config`) are resolved to their real host name with `ssh -G`.
    public func webURL(remote: String = "origin") async throws -> URL? {
        let output = try await git(["remote", "get-url", "--end-of-options", remote], allowFailure: true)
        guard output.exitCode == 0 else { return nil }
        let address = output.text.trimmingCharacters(in: .whitespacesAndNewlines)
        var resolved: [String: String] = [:]
        if let alias = Self.sshHost(ofRemote: address) {
            resolved[alias] = await SSHHostResolver.shared.hostName(for: alias, environment: runner.environment)
        }
        return Self.webURL(fromRemote: address) { resolved[$0] ?? nil }
    }

    /// Address to open a pull request (merge request on GitLab) for `branch`; `nil` on unknown hosts.
    public func pullRequestURL(for branch: String, remote: String = "origin") async throws -> URL? {
        guard let web = try await webURL(remote: remote) else { return nil }
        return Self.pullRequestURL(web: web, branch: branch)
    }

    /// Code-hosting services whose pull-request page the app knows how to open.
    public enum HostingService: String, Sendable, Hashable {
        case github
        case gitlab
        case bitbucket

        /// The service of a web address: `github.com`, `gitlab.com`, `bitbucket.org`, and self-hosted
        /// `github.*` (GitHub Enterprise) or `gitlab.*` servers.
        public init?(webURL: URL) {
            guard let host = webURL.host()?.lowercased() else { return nil }
            if host == "github.com" || host.hasPrefix("github.") {
                self = .github
            } else if host == "gitlab.com" || host.hasPrefix("gitlab.") {
                self = .gitlab
            } else if host == "bitbucket.org" {
                self = .bitbucket
            } else {
                return nil
            }
        }

        /// Display name of the service.
        public var name: String {
            switch self {
            case .github: "GitHub"
            case .gitlab: "GitLab"
            case .bitbucket: "Bitbucket"
            }
        }
    }

    /// Address to open a pull request for `branch` on the repository at `web`; `nil` on unknown hosts.
    public static func pullRequestURL(web: URL, branch: String) -> URL? {
        let encoded = branch.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed.subtracting(["&", "+", "=", "#"])) ?? branch
        switch HostingService(webURL: web) {
        case .bitbucket:
            return URL(string: web.absoluteString + "/pull-requests/new?source=\(encoded)&t=1")
        case .github:
            return URL(string: web.absoluteString + "/compare/\(encoded)?expand=1")
        case .gitlab:
            return URL(string: web.absoluteString + "/-/merge_requests/new?merge_request%5Bsource_branch%5D=\(encoded)")
        case nil:
            return nil
        }
    }

    /// The host of an SSH remote (scp-like `[user@]host:path` or `ssh://`), which may be an alias from
    /// `~/.ssh/config`; `nil` for other remotes.
    static func sshHost(ofRemote remote: String) -> String? {
        guard let parts = remoteParts(remote), parts.isSSH else { return nil }
        return parts.host
    }

    private static func remoteParts(_ remote: String) -> (host: String, port: Int?, path: String, scheme: String, isSSH: Bool)? {
        var host: String
        var port: Int?
        var path: String
        var scheme = "https"
        var isSSH = false
        if remote.contains("://") {
            guard let components = URLComponents(string: remote), let parsedHost = components.host, !parsedHost.isEmpty,
                  let remoteScheme = components.scheme?.lowercased(),
                  ["https", "http", "ssh", "git", "git+ssh", "ssh+git"].contains(remoteScheme)
            else { return nil }
            host = parsedHost
            path = components.percentEncodedPath
            if remoteScheme == "http" || remoteScheme == "https" {
                scheme = remoteScheme
                port = components.port
            }
            isSSH = remoteScheme.contains("ssh")
        } else {
            // scp-like syntax. A slash before the colon means a local path.
            guard let colon = remote.firstIndex(of: ":"), !remote[..<colon].contains("/") else { return nil }
            host = String(remote[..<colon].split(separator: "@").last ?? "")
            path = "/" + remote[remote.index(after: colon)...].drop { $0 == "/" }
            isSSH = true
        }
        host = host.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        guard !host.isEmpty else { return nil }
        return (host, port, path, scheme, isSSH)
    }

    /// SSH endpoints whose web pages live on another host.
    static let sshWebHosts = [
        "ssh.github.com": "github.com", "altssh.gitlab.com": "gitlab.com", "altssh.bitbucket.org": "bitbucket.org",
    ]

    /// Web address for a remote URL. Credentials are never kept; ssh ports are dropped (they are not the web
    /// port). Supports `scheme://[user[:password]@]host[:port]/path` and scp-like `[user@]host:path`.
    /// `sshHostName` gives the real host name of an SSH host alias (`nil` keeps the name as written).
    static func webURL(fromRemote remote: String, sshHostName: (String) -> String? = { _ in nil }) -> URL? {
        guard let parts = remoteParts(remote) else { return nil }
        var host = parts.host
        var path = parts.path
        if parts.isSSH {
            host = sshHostName(host) ?? host
            host = sshWebHosts[host.lowercased()] ?? host
            // Azure DevOps: ssh.dev.azure.com:v3/org/project/repo → dev.azure.com/org/project/_git/repo.
            if host.lowercased() == "ssh.dev.azure.com" {
                let parts = path.split(separator: "/")
                guard parts.count == 4, parts[0] == "v3" else { return nil }
                host = "dev.azure.com"
                path = "/\(parts[1])/\(parts[2])/_git/\(parts[3])"
            }
        }
        while path.hasSuffix("/") { path.removeLast() }
        if path.hasSuffix(".git") { path.removeLast(4) }
        guard path.count > 1 else { return nil }

        var web = URLComponents()
        web.scheme = parts.scheme
        web.host = host
        web.port = parts.port
        web.percentEncodedPath = path
        return web.url
    }

    /// Ignored folders (`node_modules`, `dist`, `.next`…), relative to the repository root and without a trailing
    /// slash. Changes inside them never affect `status`, so `RepoWatcher` can skip them.
    public func ignoredDirectories() async throws -> [String] {
        let output = try await git(["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"])
        return output.stdout.split(separator: 0).compactMap { record in
            let path = String(decoding: record, as: UTF8.self)
            return path.hasSuffix("/") ? String(path.dropLast()) : nil
        }
    }

    // MARK: - Changes

    public func stage(_ paths: [String]) async throws {
        guard !paths.isEmpty else { return }
        try await git(["add", "--"] + paths, options: Self.literalPaths)
    }

    /// Stages every change, except untracked folders that are git repositories themselves (an agent's clone
    /// inside the project): adding one would commit it as a bare commit pointer. Returns the ones left out.
    @discardableResult
    public func stageAll() async throws -> [String] {
        let nested = try await status().changes
            .filter { $0.isUntracked && $0.isDirectory && isRepository(at: $0.path) }
            .map { String($0.path.dropLast()) }
        // `exclude` and `literal` magic: names with `*` or `[` are not patterns.
        let excluded = nested.map { ":(exclude,literal)\($0)" }
        try await git(["add", "--all"] + (excluded.isEmpty ? [] : ["--", "."] + excluded))
        return nested
    }

    private func isRepository(at path: String) -> Bool {
        FileManager.default.fileExists(atPath: url.appending(path: path).appending(path: ".git").path)
    }

    /// Unstages `paths`. A staged rename listed by its new path also gets the deletion of its original path
    /// unstaged (this costs one `status`; `unstage(_: [FileChange])` avoids it).
    public func unstage(_ paths: [String]) async throws {
        guard !paths.isEmpty else { return }
        let requested = Set(paths)
        let originals = try await status(untrackedFiles: .no).changes
            .filter { $0.originalPath != nil && requested.contains($0.path) }
            .compactMap(\.originalPath)
        try await unstage(paths: paths + originals)
    }

    /// Unstages `changes`, including the original path of renames.
    public func unstage(_ changes: [FileChange]) async throws {
        try await unstage(paths: changes.map(\.path) + changes.compactMap(\.originalPath))
    }

    private func unstage(paths: [String]) async throws {
        guard !paths.isEmpty else { return }
        if try await hasCommits() {
            try await git(["restore", "--staged", "--"] + paths, options: Self.literalPaths)
        } else {
            try await git(["rm", "--cached", "-r", "-q", "--"] + paths, options: Self.literalPaths)
        }
    }

    public func unstageAll() async throws {
        if try await hasCommits() {
            try await git(["reset", "-q"])
        } else {
            try await git(["rm", "--cached", "-r", "-q", "."], allowFailure: true)
        }
    }

    /// Discards unstaged changes. Untracked files are deleted. Untracked folders (nested repositories) are never
    /// deleted: the other changes are discarded and then an error lists them.
    public func discard(_ changes: [FileChange]) async throws {
        let nested = changes.filter { $0.isUntracked && $0.isDirectory }.map(\.path)
        let untracked = changes.filter { $0.isUntracked && !$0.isDirectory }.map(\.path)
        let tracked = changes.filter { !$0.isUntracked }.map(\.path)
        if !tracked.isEmpty {
            try await git(["restore", "--worktree", "--"] + tracked, options: Self.literalPaths)
        }
        if !untracked.isEmpty {
            try await git(["clean", "-f", "-q", "--"] + untracked, options: Self.literalPaths)
        }
        if !nested.isEmpty {
            let list = nested.joined(separator: ", ")
            throw GitError(
                arguments: ["clean"], exitCode: 1,
                stderr: localized("Not deleted because they are nested repositories: \(list)")
            )
        }
    }

    /// Commits with the message exactly as the user wrote it (only surrounding blank lines and trailing spaces
    /// are trimmed; lines starting with `#` are kept).
    public func commit(message: String) async throws {
        try await git(["commit", "--cleanup=whitespace", "-F", "-"], input: Data(message.utf8))
    }

    private func hasCommits() async throws -> Bool {
        try await refExists("HEAD")
    }

    private func refExists(_ ref: String) async throws -> Bool {
        try await git(["rev-parse", "-q", "--verify", "--end-of-options", ref], allowFailure: true).exitCode == 0
    }

    // MARK: - Branches

    /// Switches to a branch. For a remote branch without a local one, creates the local branch tracking it.
    public func checkout(_ branch: Branch) async throws {
        if branch.isRemote {
            if try await refExists("refs/heads/\(branch.localName)") {
                try await git(["switch", "--end-of-options", branch.localName])
            } else {
                try await git(["switch", "--track", "--end-of-options", branch.name])
            }
        } else {
            try await git(["switch", "--end-of-options", branch.name])
        }
    }

    public func checkout(branchNamed name: String) async throws {
        try await git(["switch", "--end-of-options", name])
    }

    public enum SwitchResult: Sendable, Equatable {
        case switched
        case alreadyOnBranch
        case notFound
    }

    /// Switches to branch `name` if it exists locally or on a remote (then creating the local branch tracking it,
    /// preferring `origin`). Meant to switch many repositories to the same branch, so it avoids `status`.
    public func switchToBranch(named name: String) async throws -> SwitchResult {
        if try await currentBranchName() == name { return .alreadyOnBranch }
        if try await refExists("refs/heads/\(name)") {
            try await git(["switch", "--end-of-options", name])
            return .switched
        }
        let output = try await git(["for-each-ref", "--format=%(refname)%00%(refname:short)", "refs/remotes/*/\(name)"])
        let remotes = output.text.split(separator: "\n").compactMap { line -> Branch? in
            let fields = line.split(separator: "\0", omittingEmptySubsequences: false)
            guard fields.count == 2 else { return nil }
            return Branch(ref: String(fields[0]), name: String(fields[1]), commit: "")
        }.filter { $0.localName == name }
        guard let remote = remotes.first(where: { $0.remote == "origin" }) ?? remotes.first else { return .notFound }
        try await git(["switch", "--track", "--end-of-options", remote.name])
        return .switched
    }

    /// Creates branch `name` from `start` (or HEAD) and switches to it. It never tracks `start`: the first push
    /// publishes it under its own name.
    public func createBranch(_ name: String, from start: String? = nil) async throws {
        try await git(["switch", "--no-track", "-c", name] + (start.map { ["--end-of-options", $0] } ?? []))
    }

    // MARK: - Remote

    public func fetch() async throws {
        try await git(["fetch", "--all", "--prune", "--progress"], idleTimeout: Self.networkTimeout)
    }

    /// Honours `pull.rebase` and `branch.<name>.rebase` when configured; otherwise integrates with a merge.
    /// If it stops on conflicts, `operationInProgress()` tells which operation to continue or abort.
    public func pull() async throws {
        let configured = try await git(["config", "--get", "pull.rebase"], allowFailure: true).exitCode == 0
        // `-c pull.rebase=false` instead of `--no-rebase`: a per-branch `branch.<name>.rebase` still wins.
        try await git(
            ["pull", "--no-edit", "--progress"], options: configured ? [] : ["-c", "pull.rebase=false"],
            idleTimeout: Self.networkTimeout
        )
    }

    /// Pushes the current branch. When it has no upstream, its upstream has another name (a branch created
    /// from `origin/main` with tracking) or its remote branch was deleted, it is published under its own name and
    /// starts tracking that. Without an upstream it goes to `mainRemote()`.
    public func push() async throws {
        guard let branch = try await currentBranchName() else {
            throw GitError(arguments: ["push"], exitCode: 1, stderr: localized("Detached HEAD: there is no branch to push."))
        }
        let upstream = try await upstream(of: branch)
        if let upstream, upstream.ref == "refs/heads/\(branch)", !upstream.gone {
            try await git(["push", "--progress"], idleTimeout: Self.pushTimeout)
            return
        }
        let remote = try await Self.mainRemote(upstreamRemote: upstream?.remote, remotes: remotes()) ?? "origin"
        try await git(
            ["push", "--progress", "--set-upstream", "--end-of-options", remote, "refs/heads/\(branch):refs/heads/\(branch)"],
            idleTimeout: Self.pushTimeout
        )
    }

    /// Remote and remote ref the branch tracks, and whether that remote branch is gone; `nil` without an upstream
    /// or when it tracks a local branch.
    private func upstream(of branch: String) async throws -> (remote: String, ref: String, gone: Bool)? {
        let output = try await git([
            "for-each-ref", "--format=%(upstream:remotename)%00%(upstream:remoteref)%00%(upstream:track,nobracket)",
            "refs/heads/\(branch)",
        ])
        let fields = output.text.trimmingCharacters(in: .newlines).split(separator: "\0", omittingEmptySubsequences: false)
        guard fields.count == 3, !fields[0].isEmpty, fields[0] != ".", !fields[1].isEmpty else { return nil }
        return (String(fields[0]), String(fields[1]), fields[2] == "gone")
    }

    // MARK: - Merge and other operations

    public enum MergeResult: Sendable, Equatable {
        case upToDate
        case merged
        case conflicts([String])
    }

    /// Merges `ref` (e.g. `origin/main`) into the current branch.
    public func merge(_ ref: String) async throws -> MergeResult {
        // Otherwise the conflicts of the operation already in progress would look like this merge's.
        if try await operationInProgress() != nil {
            throw GitError(
                arguments: ["merge", ref], exitCode: 1,
                stderr: localized("A merge, rebase or similar operation is in progress. Finish or abort it first."),
                kind: .operationInProgress
            )
        }
        let output = try await git(["merge", "--no-edit", "--end-of-options", ref], allowFailure: true)
        if output.exitCode == 0 {
            return output.text.contains("Already up to date") ? .upToDate : .merged
        }
        let error = GitError(arguments: ["merge", ref], exitCode: output.exitCode, stderr: output.stderr + "\n" + output.text)
        let conflicted = try await status(untrackedFiles: .no).conflicted.map(\.path)
        if !conflicted.isEmpty { return .conflicts(conflicted) }
        throw error
    }

    public enum ConflictSide: Sendable {
        /// The version of the current branch.
        case ours
        /// The version of the branch being merged.
        case theirs
    }

    /// Resolves a conflict by keeping one side's whole version. If that side deleted the file, resolving means
    /// accepting the deletion.
    public func resolve(_ path: String, using side: ConflictSide) async throws {
        // Index stages of the conflicted file: 1 base, 2 ours, 3 theirs.
        let entries = try await git(["ls-files", "-u", "-z", "--", path], options: Self.literalPaths)
        let stages = Set(entries.stdout.split(separator: 0).compactMap { record -> Int? in
            let fields = String(decoding: record, as: UTF8.self).split(separator: "\t", maxSplits: 1)
            return fields.first?.split(separator: " ").last.flatMap { Int($0) }
        })
        let wanted = side == .ours ? 2 : 3
        if stages.isEmpty || stages.contains(wanted) {
            if !stages.isEmpty {
                try await git(["checkout", side == .ours ? "--ours" : "--theirs", "--", path], options: Self.literalPaths)
            }
            try await git(["add", "--", path], options: Self.literalPaths)
        } else {
            try await git(["rm", "-q", "--", path], options: Self.literalPaths)
        }
    }

    public func markResolved(_ paths: [String]) async throws {
        try await stage(paths)
    }

    /// An operation that stopped half-way and must be continued or aborted.
    public enum Operation: String, Sendable, Hashable, Codable {
        case merge
        case rebase
        case cherryPick
        case revert
        /// `git am`.
        case applyMailbox
    }

    /// The operation in progress, read from the `.git` folder without running git when possible.
    public func operationInProgress() async throws -> Operation? {
        if let gitDir = localGitDirectory() { return Self.operation(inGitDirectory: gitDir) }
        return Self.operation(inGitDirectory: try await gitDirectory())
    }

    static func operation(inGitDirectory gitDir: URL) -> Operation? {
        let fileManager = FileManager.default
        func exists(_ name: String) -> Bool { fileManager.fileExists(atPath: gitDir.appending(path: name).path) }
        if exists("rebase-merge") { return .rebase }
        if exists("rebase-apply") { return exists("rebase-apply/applying") ? .applyMailbox : .rebase }
        if exists("MERGE_HEAD") { return .merge }
        if exists("CHERRY_PICK_HEAD") { return .cherryPick }
        if exists("REVERT_HEAD") { return .revert }
        // A multi-commit cherry-pick or revert that stopped between commits.
        if let todo = try? String(contentsOf: gitDir.appending(path: "sequencer/todo"), encoding: .utf8) {
            return todo.hasPrefix("revert") ? .revert : .cherryPick
        }
        return nil
    }

    /// Continues the operation in progress once its conflicts are resolved (a merge is committed with its
    /// default message).
    public func continueOperation() async throws {
        switch try await operationInProgress() {
        case .merge: try await git(["commit", "--no-edit"])
        case .rebase: try await git(["rebase", "--continue"])
        case .cherryPick: try await git(["cherry-pick", "--continue"])
        case .revert: try await git(["revert", "--continue"])
        case .applyMailbox: try await git(["am", "--continue"])
        case nil: throw noOperation()
        }
    }

    /// Aborts the operation in progress, going back to the state before it started.
    public func abortOperation() async throws {
        switch try await operationInProgress() {
        case .merge: try await git(["merge", "--abort"])
        case .rebase: try await git(["rebase", "--abort"])
        case .cherryPick: try await git(["cherry-pick", "--abort"])
        case .revert: try await git(["revert", "--abort"])
        case .applyMailbox: try await git(["am", "--abort"])
        case nil: throw noOperation()
        }
    }

    private func noOperation() -> GitError {
        GitError(arguments: ["status"], exitCode: 1, stderr: localized("There is no operation in progress."))
    }
}

extension String {
    /// The rest of the string after `prefix`, or `nil` if it does not start with it.
    func after(_ prefix: String) -> Substring? {
        hasPrefix(prefix) ? dropFirst(prefix.count) : nil
    }
}
