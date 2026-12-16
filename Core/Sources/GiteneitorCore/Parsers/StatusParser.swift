import Foundation

/// Parses `git status --porcelain=v2 --branch -z`.
public enum StatusParser {
    public static func parse(_ data: Data) -> RepoStatus {
        var head = HeadState()
        var hasAheadBehind = false
        var changes: [FileChange] = []
        var records = data.split(separator: 0, omittingEmptySubsequences: true)
            .map { String(decoding: $0, as: UTF8.self) }[...]

        while let record = records.popFirst() {
            guard let type = record.first else { continue }
            switch type {
            case "#":
                parseHeader(record, into: &head)
                if record.hasPrefix("# branch.ab ") { hasAheadBehind = true }
            case "1":
                // 1 XY sub mH mI mW hH hI path
                let fields = record.split(separator: " ", maxSplits: 8, omittingEmptySubsequences: false)
                guard fields.count == 9 else { continue }
                let (staged, unstaged) = kinds(fields[1])
                changes.append(FileChange(path: String(fields[8]), staged: staged, unstaged: unstaged))
            case "2":
                // 2 XY sub mH mI mW hH hI Xscore path, followed by a record with the original path.
                let fields = record.split(separator: " ", maxSplits: 9, omittingEmptySubsequences: false)
                let original = records.popFirst()
                guard fields.count == 10 else { continue }
                let (staged, unstaged) = kinds(fields[1])
                changes.append(FileChange(
                    path: String(fields[9]), originalPath: original, staged: staged, unstaged: unstaged
                ))
            case "u":
                // u XY sub m1 m2 m3 mW h1 h2 h3 path
                let fields = record.split(separator: " ", maxSplits: 10, omittingEmptySubsequences: false)
                guard fields.count == 11 else { continue }
                changes.append(FileChange(
                    path: String(fields[10]), staged: .conflicted, unstaged: .conflicted,
                    conflict: ConflictKind(code: fields[1])
                ))
            case "?":
                changes.append(FileChange(path: String(record.dropFirst(2)), staged: nil, unstaged: .untracked))
            default:
                continue
            }
        }
        // git leaves out `branch.ab` when the upstream's remote branch does not exist any more.
        head.upstreamGone = head.upstream != nil && !hasAheadBehind
        return RepoStatus(head: head, changes: changes)
    }

    private static func parseHeader(_ record: String, into head: inout HeadState) {
        let parts = record.split(separator: " ", maxSplits: 2, omittingEmptySubsequences: false)
        guard parts.count == 3 else { return }
        let value = String(parts[2])
        switch parts[1] {
        case "branch.oid":
            head.commit = value == "(initial)" ? nil : value
        case "branch.head":
            head.branch = value == "(detached)" ? nil : value
        case "branch.upstream":
            head.upstream = value
        case "branch.ab":
            for token in value.split(separator: " ") {
                if token.hasPrefix("+") { head.ahead = Int(token.dropFirst()) ?? 0 }
                if token.hasPrefix("-") { head.behind = Int(token.dropFirst()) ?? 0 }
            }
        default:
            break
        }
    }

    private static func kinds(_ xy: Substring) -> (ChangeKind?, ChangeKind?) {
        let chars = Array(xy)
        guard chars.count == 2 else { return (nil, nil) }
        return (kind(chars[0]), kind(chars[1]))
    }

    private static func kind(_ char: Character) -> ChangeKind? {
        switch char {
        case "M": .modified
        case "A": .added
        case "D": .deleted
        case "R": .renamed
        case "C": .copied
        case "T": .typeChanged
        case "U": .conflicted
        default: nil
        }
    }
}
