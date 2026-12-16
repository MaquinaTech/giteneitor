import Foundation

/// Kind of change of a file, in the index or in the working tree.
public enum ChangeKind: Sendable, Hashable, Codable {
    case modified
    case added
    case deleted
    case renamed
    case copied
    case typeChanged
    case untracked
    case conflicted

    /// Short letter for the UI (M, A, D…).
    public var letter: String {
        switch self {
        case .modified: "M"
        case .added: "A"
        case .deleted: "D"
        case .renamed: "R"
        case .copied: "C"
        case .typeChanged: "T"
        case .untracked: "U"
        case .conflicted: "!"
        }
    }
}

/// Which sides of a merge touched a conflicted file (porcelain v2 `u` records).
public enum ConflictKind: String, Sendable, Hashable, Codable {
    /// `DD`: both sides deleted it.
    case bothDeleted
    /// `AU`: added by us only.
    case addedByUs
    /// `UD`: deleted by them, modified by us.
    case deletedByThem
    /// `UA`: added by them only.
    case addedByThem
    /// `DU`: deleted by us, modified by them.
    case deletedByUs
    /// `AA`: added by both sides.
    case bothAdded
    /// `UU`: modified by both sides.
    case bothModified

    init?(code: Substring) {
        switch code {
        case "DD": self = .bothDeleted
        case "AU": self = .addedByUs
        case "UD": self = .deletedByThem
        case "UA": self = .addedByThem
        case "DU": self = .deletedByUs
        case "AA": self = .bothAdded
        case "UU": self = .bothModified
        default: return nil
        }
    }

    /// Our side (the current branch) has a version of the file.
    public var oursExists: Bool { ![.bothDeleted, .addedByThem, .deletedByUs].contains(self) }
    /// Their side (the branch being merged) has a version of the file.
    public var theirsExists: Bool { ![.bothDeleted, .addedByUs, .deletedByThem].contains(self) }
}

/// A changed file. `staged` describes the index and `unstaged` the working tree.
public struct FileChange: Sendable, Hashable, Identifiable, Codable {
    public let path: String
    /// Original path of a rename or copy.
    public let originalPath: String?
    public let staged: ChangeKind?
    public let unstaged: ChangeKind?
    /// Details of a conflicted file.
    public let conflict: ConflictKind?

    public var id: String { path }

    public init(
        path: String, originalPath: String? = nil, staged: ChangeKind?, unstaged: ChangeKind?,
        conflict: ConflictKind? = nil
    ) {
        self.path = path
        self.originalPath = originalPath
        self.staged = staged
        self.unstaged = unstaged
        self.conflict = conflict
    }

    public var isConflicted: Bool { staged == .conflicted || unstaged == .conflicted }
    public var isUntracked: Bool { unstaged == .untracked }
    /// An untracked directory: git lists nested repositories this way (`sub/`).
    public var isDirectory: Bool { path.hasSuffix("/") }
    public var fileName: String { (path as NSString).lastPathComponent }
}

/// Current branch and how it relates to its upstream.
public struct HeadState: Sendable, Hashable, Codable {
    /// `nil` when HEAD is detached.
    public var branch: String?
    /// `nil` in a repository without commits.
    public var commit: String?
    public var upstream: String?
    /// Commits to push. While `upstreamGone`, the commits that are on no remote branch at all.
    public var ahead: Int
    public var behind: Int
    /// The branch has an upstream whose remote branch no longer exists (deleted on the server, e.g. after its pull
    /// request was merged, and pruned by a fetch). There is nothing to pull; pushing publishes the branch again.
    public var upstreamGone: Bool

    public init(
        branch: String? = nil, commit: String? = nil, upstream: String? = nil, ahead: Int = 0, behind: Int = 0,
        upstreamGone: Bool = false
    ) {
        self.branch = branch
        self.commit = commit
        self.upstream = upstream
        self.ahead = ahead
        self.behind = behind
        self.upstreamGone = upstreamGone
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.init(
            branch: try container.decodeIfPresent(String.self, forKey: .branch),
            commit: try container.decodeIfPresent(String.self, forKey: .commit),
            upstream: try container.decodeIfPresent(String.self, forKey: .upstream),
            ahead: try container.decodeIfPresent(Int.self, forKey: .ahead) ?? 0,
            behind: try container.decodeIfPresent(Int.self, forKey: .behind) ?? 0,
            upstreamGone: try container.decodeIfPresent(Bool.self, forKey: .upstreamGone) ?? false
        )
    }

    public var isDetached: Bool { branch == nil }
}

/// State of a repository. The per-section lists are computed once: the UI reads them on every render.
public struct RepoStatus: Sendable, Hashable, Codable {
    public let head: HeadState
    public let changes: [FileChange]
    public let staged: [FileChange]
    public let unstaged: [FileChange]
    public let conflicted: [FileChange]

    public init(head: HeadState = HeadState(), changes: [FileChange] = []) {
        self.head = head
        self.changes = changes
        staged = changes.filter { $0.staged != nil && !$0.isConflicted }
        unstaged = changes.filter { $0.unstaged != nil && !$0.isConflicted }
        conflicted = changes.filter(\.isConflicted)
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.init(
            head: try container.decode(HeadState.self, forKey: .head),
            changes: try container.decode([FileChange].self, forKey: .changes)
        )
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(head, forKey: .head)
        try container.encode(changes, forKey: .changes)
    }

    private enum CodingKeys: String, CodingKey { case head, changes }

    public var isClean: Bool { changes.isEmpty }

    /// A file with both staged and unstaged changes.
    public func isPartiallyStaged(_ change: FileChange) -> Bool {
        change.staged != nil && change.unstaged != nil && !change.isConflicted
    }

    public static func == (lhs: RepoStatus, rhs: RepoStatus) -> Bool {
        lhs.head == rhs.head && lhs.changes == rhs.changes
    }

    public func hash(into hasher: inout Hasher) {
        hasher.combine(head)
        hasher.combine(changes)
    }
}
