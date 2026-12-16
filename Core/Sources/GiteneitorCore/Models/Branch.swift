import Foundation

public struct Branch: Sendable, Hashable, Identifiable {
    /// Full reference, e.g. `refs/heads/PROJ-898` or `refs/remotes/origin/devel`.
    public let ref: String
    /// Short name: `PROJ-898` or `origin/devel`.
    public let name: String
    public let commit: String
    public let upstream: String?
    public let ahead: Int
    public let behind: Int
    /// The upstream branch no longer exists.
    public let upstreamGone: Bool
    public let isCurrent: Bool
    public let lastCommitDate: Date?
    public let subject: String

    public var id: String { ref }
    public var isRemote: Bool { ref.hasPrefix("refs/remotes/") }

    /// Remote it belongs to (`origin`), only for remote branches.
    public var remote: String? {
        guard isRemote, let slash = name.firstIndex(of: "/") else { return nil }
        return String(name[..<slash])
    }

    /// Name without the remote: `origin/devel` → `devel`.
    public var localName: String {
        guard isRemote, let slash = name.firstIndex(of: "/") else { return name }
        return String(name[name.index(after: slash)...])
    }

    public init(
        ref: String, name: String, commit: String, upstream: String? = nil,
        ahead: Int = 0, behind: Int = 0, upstreamGone: Bool = false,
        isCurrent: Bool = false, lastCommitDate: Date? = nil, subject: String = ""
    ) {
        self.ref = ref
        self.name = name
        self.commit = commit
        self.upstream = upstream
        self.ahead = ahead
        self.behind = behind
        self.upstreamGone = upstreamGone
        self.isCurrent = isCurrent
        self.lastCommitDate = lastCommitDate
        self.subject = subject
    }
}

/// Branches that are not pushed to directly. Only used to flag them in the UI; the real protection
/// is enforced by the server.
public struct ProtectedBranches: Sendable, Hashable {
    public var names: Set<String>

    public init(_ names: Set<String> = ["main", "master"]) {
        self.names = names
    }

    public func contains(_ branchName: String) -> Bool {
        names.contains(branchName)
    }

    public func contains(_ branch: Branch) -> Bool {
        names.contains(branch.localName)
    }
}
