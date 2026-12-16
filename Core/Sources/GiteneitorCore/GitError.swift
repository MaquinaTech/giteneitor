import Foundation

/// A failed git command, with a readable explanation for the UI.
public struct GitError: Error, LocalizedError, Sendable, Equatable {
    public enum Kind: Sendable, Equatable {
        /// The server rejected the push (e.g. a protected branch).
        case pushRejectedByServer
        /// The remote has commits that are not in the local branch.
        case pushNeedsPull
        /// SSH key, permissions or credentials.
        case authentication
        /// The remote repository does not exist or is not accessible.
        case remoteRepositoryNotFound
        /// The remote cannot be reached.
        case network
        /// Local changes that the operation would overwrite.
        case localChangesWouldBeOverwritten
        /// The branches diverged and git does not know how to integrate them.
        case divergentBranches
        /// The operation left conflicts, or there are unresolved conflicts.
        case conflicts
        /// A merge, rebase, cherry-pick or revert is already in progress.
        case operationInProgress
        /// Nothing to commit.
        case nothingToCommit
        /// A hook (husky, lint-staged…) rejected the operation.
        case hookFailed
        /// The command exceeded its time limit.
        case timeout
        case other
    }

    static let timeoutMarker = "giteneitor: timeout"

    public let arguments: [String]
    public let exitCode: Int32
    public let stderr: String

    /// Set when the app itself detected the problem; otherwise the kind comes from git's message.
    private let detectedKind: Kind?
    /// For a timeout: the seconds git ran without printing anything before it was stopped. `nil` when a limit on
    /// the total time was hit instead.
    let silentSeconds: Int?

    public init(arguments: [String], exitCode: Int32, stderr: String) {
        self.init(arguments: arguments, exitCode: exitCode, stderr: stderr, kind: nil)
    }

    init(arguments: [String], exitCode: Int32, stderr: String, kind: Kind?, silentSeconds: Int? = nil) {
        self.arguments = arguments
        self.exitCode = exitCode
        self.stderr = stderr
        self.detectedKind = kind
        self.silentSeconds = silentSeconds
    }

    /// git was stopped by a time limit: `silence` is the idle limit that fired, or `nil` for a total one.
    static func timedOut(arguments: [String], silence: Duration?) -> GitError {
        GitError(
            arguments: arguments, exitCode: -1, stderr: timeoutMarker, kind: .timeout,
            silentSeconds: silence.map { Int($0.components.seconds) }
        )
    }

    public var kind: Kind { detectedKind ?? Self.classify(stderr) }

    /// git's original message, without progress lines or surrounding whitespace.
    public var details: String { Self.withoutProgress(stderr).trimmingCharacters(in: .whitespacesAndNewlines) }

    public var errorDescription: String? {
        switch kind {
        case .pushRejectedByServer: localized("The server rejected the push. The branch may be protected.")
        case .pushNeedsPull: localized("The remote has changes you don't have. Pull before pushing.")
        case .authentication: localized("Could not authenticate with the remote. Check your SSH key or credentials.")
        case .remoteRepositoryNotFound: localized("The remote repository was not found, or you don't have access to it.")
        case .network: localized("Could not connect to the remote.")
        case .localChangesWouldBeOverwritten:
            localized("You have local changes that would be lost. Commit or discard them first.")
        case .divergentBranches: localized("Your branch and the remote one have diverged.")
        case .conflicts: localized("There are conflicts to resolve.")
        case .operationInProgress:
            localized("A merge, rebase or similar operation is in progress. Finish or abort it first.")
        case .nothingToCommit: localized("There are no staged changes to commit.")
        case .hookFailed: localized("A git hook rejected the operation. Check the details.")
        case .timeout:
            // Honest about the cause: the remote may be slow, but so may a pre-push hook running the tests quietly.
            switch silentSeconds {
            case let seconds? where seconds >= 60:
                localized("git produced no output for \(seconds / 60) minutes and was stopped. A slow hook or the network may be the cause.")
            case let seconds?:
                localized("git produced no output for \(seconds) seconds and was stopped. A slow hook or the network may be the cause.")
            case nil:
                localized("git took too long and was stopped.")
            }
        case .other:
            details.isEmpty ? localized("git \(arguments.first ?? "") failed (code \(Int(exitCode))).") : details
        }
    }

    /// Classifies git's (English, `LC_MESSAGES=C`) output. The phrases are git's own wording, so branch or
    /// file names echoed in a message (`fix-conflict-x`) do not change the result.
    static func classify(_ stderr: String) -> Kind {
        let text = stderr.lowercased()
        func has(_ needles: String...) -> Bool { needles.contains { text.contains($0) } }

        if text.contains(timeoutMarker) { return .timeout }
        if has("husky - ", "hook exited with error", "pre-commit hook", "commit-msg hook", "pre-push hook",
               "lint-staged failed") {
            return .hookFailed
        }
        if has("pre-receive hook declined", "protected branch", "[remote rejected]") {
            return .pushRejectedByServer
        }
        if has("(fetch first)", "(non-fast-forward)", "updates were rejected because",
               "tip of your current branch is behind") {
            return .pushNeedsPull
        }
        if has("repository not found", "does not appear to be a git repository") || text.contains(/repository '[^']*' not found/) {
            return .remoteRepositoryNotFound
        }
        if has("permission denied (publickey", "authentication failed", "could not read username",
               "could not read password", "host key verification failed", "access denied",
               "requested url returned error: 401", "requested url returned error: 403")
            || text.contains(/permission to \S+ denied/) {
            return .authentication
        }
        if has("could not resolve host", "connection timed out", "operation timed out", "network is unreachable",
               "connection refused", "connection reset", "failed to connect to", "could not read from remote repository") {
            return .network
        }
        if has("would be overwritten", "please commit your changes or stash them",
               "cannot pull with rebase: you have unstaged changes", "your index contains uncommitted changes") {
            return .localChangesWouldBeOverwritten
        }
        if has("divergent branches", "need to specify how to reconcile", "diverging branches",
               "not possible to fast-forward") {
            return .divergentBranches
        }
        if has("conflict (", "automatic merge failed", "fix conflicts and then", "resolve all conflicts manually",
               "needs merge", "unmerged files", "you need to resolve your current index first") {
            return .conflicts
        }
        if has("you have not concluded your merge", "merge_head exists", "already a rebase-merge directory",
               "already a rebase-apply directory", "cherry-pick or revert is already in progress",
               "in the middle of an am session") {
            return .operationInProgress
        }
        if has("nothing to commit", "no changes added to commit", "nothing added to commit") {
            return .nothingToCommit
        }
        return .other
    }

    /// Removes transfer progress (`Receiving objects: 45% (…)\r…`), which commands run with `--progress`
    /// print to stderr. Of each `\r`-rewritten line only its final state is kept.
    static func withoutProgress(_ text: String) -> String {
        text.split(separator: "\n", omittingEmptySubsequences: false)
            .map { line in line.split(separator: "\r").last.map(String.init) ?? "" }
            .filter { !$0.contains(progressLine) }
            .joined(separator: "\n")
    }

    nonisolated(unsafe) private static let progressLine =
        /^(remote: )?(Enumerating objects|Counting objects|Compressing objects|Writing objects|Receiving objects|Resolving deltas|Unpacking objects|Total \d+|Delta compression|Checking connectivity|Updating files|(Uploading|Downloading) LFS objects|Filtering content)/
}
