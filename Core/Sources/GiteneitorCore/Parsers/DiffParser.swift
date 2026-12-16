import Foundation

/// Parses unified diffs from `git diff` (with `a/` and `b/` prefixes).
///
/// Hunks are read by their line counts, so blank context lines written as empty lines
/// (`diff.suppressBlankEmpty`) keep their numbers. Combined diffs (`diff --cc`, conflicted files) are skipped.
public enum DiffParser {
    public static func parse(_ output: String) -> [FileDiff] {
        parse(Data(output.utf8))
    }

    public static func parse(_ data: Data) -> [FileDiff] {
        var files: [FileDiff] = []
        var current: FileDiff?
        var hunk: DiffHunk?
        var oldLine = 0
        var newLine = 0
        var oldLeft = 0
        var newLeft = 0

        func flushHunk() {
            if let finished = hunk { current?.hunks.append(finished) }
            hunk = nil
        }
        func flushFile() {
            flushHunk()
            if let finished = current { files.append(finished) }
            current = nil
        }

        let lines = data.split(separator: 10, omittingEmptySubsequences: false)
        for (index, rawLine) in lines.enumerated() {
            // Split by bytes: in `String`, "\r\n" is a single character and would merge lines.
            let bytes = rawLine.last == 13 ? rawLine.dropLast() : rawLine
            if index == lines.count - 1 && bytes.isEmpty { break }

            if var open = hunk {
                // 0 stands for an empty line: a blank context line under `diff.suppressBlankEmpty`.
                let first = bytes.first ?? 0
                if oldLeft > 0 || newLeft > 0 || first == UInt8(ascii: "\\") {
                    let text = String(decoding: bytes.dropFirst(), as: UTF8.self)
                    var handled = true
                    switch first {
                    case UInt8(ascii: "+") where newLeft > 0:
                        open.lines.append(DiffLine(kind: .added, text: text, oldNumber: nil, newNumber: newLine))
                        newLine += 1
                        newLeft -= 1
                    case UInt8(ascii: "-") where oldLeft > 0:
                        open.lines.append(DiffLine(kind: .removed, text: text, oldNumber: oldLine, newNumber: nil))
                        oldLine += 1
                        oldLeft -= 1
                    case UInt8(ascii: " ") where oldLeft > 0 && newLeft > 0,
                         0 where oldLeft > 0 && newLeft > 0:
                        open.lines.append(DiffLine(kind: .context, text: text, oldNumber: oldLine, newNumber: newLine))
                        oldLine += 1
                        newLine += 1
                        oldLeft -= 1
                        newLeft -= 1
                    case UInt8(ascii: "\\"):
                        // Kept whole, as git prints it: `\ No newline at end of file`.
                        let note = String(decoding: bytes, as: UTF8.self)
                        open.lines.append(DiffLine(kind: .noNewline, text: note, oldNumber: nil, newNumber: nil))
                    default:
                        handled = false
                    }
                    if handled {
                        hunk = open
                        continue
                    }
                }
                flushHunk()
            }

            let line = String(decoding: bytes, as: UTF8.self)
            if line.hasPrefix("diff --git ") {
                flushFile()
                var file = FileDiff()
                (file.oldPath, file.newPath) = headerPaths(line.dropFirst("diff --git ".count))
                current = file
                continue
            }
            if line.hasPrefix("diff --cc ") || line.hasPrefix("diff --combined ") {
                flushFile()
                continue
            }
            guard current != nil else { continue }

            if line.hasPrefix("@@ ") {
                guard let parsed = parseHunkHeader(line) else { continue }
                hunk = parsed
                oldLine = parsed.oldStart
                newLine = parsed.newStart
                oldLeft = parsed.oldCount
                newLeft = parsed.newCount
            } else if line.hasPrefix("--- ") {
                current?.oldPath = path(from: line.dropFirst(4), prefix: "a/")
            } else if line.hasPrefix("+++ ") {
                current?.newPath = path(from: line.dropFirst(4), prefix: "b/")
            } else if line.hasPrefix("Binary files ") || line == "GIT binary patch" {
                current?.isBinary = true
            } else if let value = line.after("rename from ") ?? line.after("copy from ") {
                current?.oldPath = unquoted(value)
            } else if let value = line.after("rename to ") ?? line.after("copy to ") {
                current?.newPath = unquoted(value)
            } else if let mode = line.after("old mode ") ?? line.after("deleted file mode ") {
                current?.oldMode = String(mode)
                if line.hasPrefix("deleted") { current?.newPath = nil }
            } else if let mode = line.after("new mode ") ?? line.after("new file mode ") {
                current?.newMode = String(mode)
                if line.hasPrefix("new file") { current?.oldPath = nil }
            }
        }
        flushFile()
        return files
    }

    /// `@@ -12,6 +12,9 @@ context`
    static func parseHunkHeader(_ line: String) -> DiffHunk? {
        let parts = line.split(separator: " ", maxSplits: 3)
        guard parts.count >= 3, parts[0] == "@@" else { return nil }
        guard let old = parseRange(parts[1].dropFirst()), let new = parseRange(parts[2].dropFirst()) else { return nil }
        return DiffHunk(header: line, oldStart: old.start, oldCount: old.count, newStart: new.start, newCount: new.count)
    }

    private static func parseRange(_ text: Substring) -> (start: Int, count: Int)? {
        let pieces = text.split(separator: ",")
        guard let start = pieces.first.flatMap({ Int($0) }) else { return nil }
        let count = pieces.count > 1 ? Int(pieces[1]) ?? 1 : 1
        return (start, count)
    }

    /// Path of a `---`/`+++` line. git appends a tab after unquoted names that contain spaces.
    private static func path(from text: Substring, prefix: String) -> String? {
        let value: String
        if text.first == "\"" {
            value = unquoted(text)
        } else {
            value = String(text.prefix { $0 != "\t" })
        }
        if value == "/dev/null" { return nil }
        return value.hasPrefix(prefix) ? String(value.dropFirst(prefix.count)) : value
    }

    /// Paths of a `diff --git a/x b/y` header, used when there are no `---`/`+++` lines
    /// (binary files, mode changes, pure renames).
    static func headerPaths(_ text: Substring) -> (String?, String?) {
        func strip(_ value: String, _ prefix: String) -> String {
            value.hasPrefix(prefix) ? String(value.dropFirst(prefix.count)) : value
        }
        var old: String
        var rest: Substring
        if text.first == "\"" {
            let (value, end) = unquote(text)
            old = value
            rest = text[end...].drop { $0 == " " }
        } else if text.hasSuffix("\""), let space = text.range(of: " \"", options: .backwards) {
            old = String(text[..<space.lowerBound])
            rest = text[text.index(after: space.lowerBound)...]
        } else {
            // Unquoted names may contain spaces: when both sides are equal the header is symmetric.
            let count = text.count
            if count % 2 == 1 {
                let half = count / 2
                let first = text.prefix(half)
                let second = text.suffix(half)
                if first.dropFirst(2) == second.dropFirst(2) {
                    return (strip(String(first), "a/"), strip(String(second), "b/"))
                }
            }
            guard let split = text.range(of: " b/") else { return (nil, nil) }
            old = String(text[..<split.lowerBound])
            rest = text[text.index(after: split.lowerBound)...]
        }
        old = strip(old, "a/")
        let new = rest.first == "\"" ? unquote(rest).value : String(rest)
        return (old, strip(new, "b/"))
    }

    static func unquoted(_ text: Substring) -> String {
        text.first == "\"" ? unquote(text).value : String(text)
    }

    /// Decodes a C-style quoted name (`"dir/\303\255ndice \"q\".txt"`), as git writes paths with
    /// special characters. Returns the value and the index after the closing quote.
    static func unquote(_ text: Substring) -> (value: String, end: Substring.Index) {
        var bytes: [UInt8] = []
        var iterator = text.utf8.indices.dropFirst().makeIterator()
        let utf8 = text.utf8
        while let index = iterator.next() {
            let byte = utf8[index]
            if byte == UInt8(ascii: "\"") {
                return (String(decoding: bytes, as: UTF8.self), utf8.index(after: index))
            }
            guard byte == UInt8(ascii: "\\"), let escapeIndex = iterator.next() else {
                bytes.append(byte)
                continue
            }
            let escape = utf8[escapeIndex]
            switch escape {
            case UInt8(ascii: "n"): bytes.append(10)
            case UInt8(ascii: "t"): bytes.append(9)
            case UInt8(ascii: "r"): bytes.append(13)
            case UInt8(ascii: "a"): bytes.append(7)
            case UInt8(ascii: "b"): bytes.append(8)
            case UInt8(ascii: "f"): bytes.append(12)
            case UInt8(ascii: "v"): bytes.append(11)
            case UInt8(ascii: "0")...UInt8(ascii: "7"):
                var value = Int(escape - UInt8(ascii: "0"))
                for _ in 0..<2 {
                    guard let next = iterator.next() else { break }
                    value = value * 8 + Int(utf8[next] &- UInt8(ascii: "0"))
                }
                bytes.append(UInt8(truncatingIfNeeded: value))
            default: bytes.append(escape)
            }
        }
        return (String(decoding: bytes, as: UTF8.self), text.endIndex)
    }
}
