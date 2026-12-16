import Foundation

/// Parses the output of `git for-each-ref` with `BranchParser.format`.
public enum BranchParser {
    /// NUL-separated fields, one record per line.
    public static let format = [
        "%(refname)", "%(refname:short)", "%(objectname:short)", "%(upstream:short)",
        "%(upstream:track,nobracket)", "%(HEAD)", "%(committerdate:unix)", "%(contents:subject)",
    ].joined(separator: "%00")

    public static func parse(_ output: String) -> [Branch] {
        // Split by bytes: in `String`, "\r\n" is a single character, so a subject ending in "\r" would swallow
        // the line break and merge two records.
        output.utf8.split(separator: UInt8(ascii: "\n")).compactMap { line in
            let fields = line.split(separator: 0, omittingEmptySubsequences: false)
                .map { String(decoding: $0, as: UTF8.self) }
            guard fields.count == 8 else { return nil }
            let ref = fields[0]
            // refs/remotes/origin/HEAD is an alias, not a branch.
            if ref.hasPrefix("refs/remotes/") && ref.hasSuffix("/HEAD") { return nil }

            let track = parseTrack(fields[4])
            return Branch(
                ref: ref,
                name: fields[1],
                commit: fields[2],
                upstream: fields[3].isEmpty ? nil : fields[3],
                ahead: track.ahead,
                behind: track.behind,
                upstreamGone: track.gone,
                isCurrent: fields[5] == "*",
                lastCommitDate: TimeInterval(fields[6]).map(Date.init(timeIntervalSince1970:)),
                subject: fields[7].hasSuffix("\r") ? String(fields[7].dropLast()) : fields[7]
            )
        }
    }

    /// Reads `ahead 2, behind 1`, `gone` or nothing.
    static func parseTrack(_ text: String) -> (ahead: Int, behind: Int, gone: Bool) {
        if text == "gone" { return (0, 0, true) }
        var ahead = 0
        var behind = 0
        for part in text.split(separator: ",") {
            let words = part.split(separator: " ")
            guard words.count == 2, let count = Int(words[1]) else { continue }
            if words[0] == "ahead" { ahead = count }
            if words[0] == "behind" { behind = count }
        }
        return (ahead, behind, false)
    }
}
