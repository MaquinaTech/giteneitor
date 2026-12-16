import Foundation

public struct DiffLine: Sendable, Hashable {
    public enum Kind: Sendable, Hashable {
        case context
        case added
        case removed
        /// `\ No newline at end of file`
        case noNewline
    }

    public let kind: Kind
    public let text: String
    public let oldNumber: Int?
    public let newNumber: Int?

    public init(kind: Kind, text: String, oldNumber: Int?, newNumber: Int?) {
        self.kind = kind
        self.text = text
        self.oldNumber = oldNumber
        self.newNumber = newNumber
    }
}

public struct DiffHunk: Sendable, Hashable {
    /// The whole `@@ -a,b +c,d @@ context` line.
    public let header: String
    public let oldStart: Int
    public let oldCount: Int
    public let newStart: Int
    public let newCount: Int
    public var lines: [DiffLine]

    public init(header: String, oldStart: Int, oldCount: Int, newStart: Int, newCount: Int, lines: [DiffLine] = []) {
        self.header = header
        self.oldStart = oldStart
        self.oldCount = oldCount
        self.newStart = newStart
        self.newCount = newCount
        self.lines = lines
    }
}

public struct FileDiff: Sendable, Hashable {
    public var oldPath: String?
    public var newPath: String?
    public var isBinary: Bool
    public var hunks: [DiffHunk]
    /// File modes (`100644`, `100755`, `120000`…) when they change, or of a new or deleted file.
    public var oldMode: String?
    public var newMode: String?
    /// The diff exceeded the size limit and was not loaded.
    public var isTooLarge: Bool

    public init(
        oldPath: String? = nil, newPath: String? = nil, isBinary: Bool = false, hunks: [DiffHunk] = [],
        oldMode: String? = nil, newMode: String? = nil, isTooLarge: Bool = false
    ) {
        self.oldPath = oldPath
        self.newPath = newPath
        self.isBinary = isBinary
        self.hunks = hunks
        self.oldMode = oldMode
        self.newMode = newMode
        self.isTooLarge = isTooLarge
    }

    public var path: String? { newPath ?? oldPath }
    /// Only the mode changed (e.g. `chmod +x`).
    public var isModeChangeOnly: Bool { hunks.isEmpty && !isBinary && oldMode != nil && newMode != nil && oldMode != newMode }
    public var additions: Int { hunks.reduce(0) { $0 + $1.lines.count { $0.kind == .added } } }
    public var deletions: Int { hunks.reduce(0) { $0 + $1.lines.count { $0.kind == .removed } } }
}
