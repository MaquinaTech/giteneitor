import Foundation

/// A file with conflict markers, split into common stretches and conflicted blocks.
public struct ConflictFile: Sendable, Hashable {
    public enum Segment: Sendable, Hashable {
        case common([String])
        case conflict(ConflictBlock)
    }

    public var segments: [Segment]
    /// The original file ended with a newline.
    public var endsWithNewline: Bool

    public var blocks: [ConflictBlock] {
        segments.compactMap { if case .conflict(let block) = $0 { block } else { nil } }
    }

    /// Builds the resolved file with one choice per block (in order).
    /// Blocks without a choice keep their original markers.
    public func resolved(with choices: [ConflictBlock.Choice?]) -> String {
        var lines: [String] = []
        var blockIndex = 0
        for segment in segments {
            switch segment {
            case .common(let common):
                lines += common
            case .conflict(let block):
                let choice = blockIndex < choices.count ? choices[blockIndex] : nil
                lines += choice.map(block.lines(for:)) ?? block.originalLines
                blockIndex += 1
            }
        }
        let joined = lines.joined(separator: "\n")
        return endsWithNewline && !lines.isEmpty ? joined + "\n" : joined
    }
}

public struct ConflictBlock: Sendable, Hashable {
    public enum Choice: Sendable, Hashable, CaseIterable {
        case ours
        case theirs
        /// Our version first, then theirs.
        case both
    }

    public var ours: [String]
    public var base: [String]?
    public var theirs: [String]
    public var oursLabel: String
    public var theirsLabel: String
    /// The lines as they were, markers included, to leave the block unresolved.
    public var originalLines: [String]

    public func lines(for choice: Choice) -> [String] {
        switch choice {
        case .ours: ours
        case .theirs: theirs
        case .both: ours + theirs
        }
    }
}

/// Reads `<<<<<<<`, `|||||||` (diff3/zdiff3), `=======` and `>>>>>>>` markers.
///
/// A marker is exactly `markerSize` characters (git's `conflict-marker-size`, 7 by default) followed by the
/// end of the line or a space and a label. Longer runs, such as a Markdown `==========` underline or the
/// longer inner markers git writes into a recursive merge base, are content.
public enum ConflictParser {
    public static func parse(_ text: String, markerSize: Int = 7) -> ConflictFile {
        var lines = text.components(separatedBy: "\n")
        // By bytes: in `String`, a final "\r\n" does not count as a "\n" suffix.
        let endsWithNewline = text.utf8.last == 10
        if endsWithNewline { lines.removeLast() }

        enum Section { case ours, base, theirs }
        var segments: [ConflictFile.Segment] = []
        var common: [String] = []
        var block: ConflictBlock?
        var section = Section.ours

        for line in lines {
            if block == nil, isMarker(line, "<", size: markerSize) {
                if !common.isEmpty { segments.append(.common(common)); common = [] }
                block = ConflictBlock(
                    ours: [], base: nil, theirs: [], oursLabel: label(line, size: markerSize), theirsLabel: "",
                    originalLines: [line]
                )
                section = .ours
                continue
            }
            guard var open = block else {
                common.append(line)
                continue
            }
            open.originalLines.append(line)
            if section == .ours, isMarker(line, "|", size: markerSize) {
                open.base = []
                section = .base
            } else if section != .theirs, isMarker(line, "=", size: markerSize, allowsLabel: false) {
                section = .theirs
            } else if section == .theirs, isMarker(line, ">", size: markerSize) {
                open.theirsLabel = label(line, size: markerSize)
                segments.append(.conflict(open))
                block = nil
                continue
            } else {
                switch section {
                case .ours: open.ours.append(line)
                case .base: open.base?.append(line)
                case .theirs: open.theirs.append(line)
                }
            }
            block = open
        }
        // Unclosed markers are plain text.
        if let unfinished = block { common += unfinished.originalLines }
        if !common.isEmpty { segments.append(.common(common)) }
        return ConflictFile(segments: segments, endsWithNewline: endsWithNewline)
    }

    private static func label(_ marker: String, size: Int) -> String {
        marker.dropFirst(size).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// `size` times `character`, then the end of the line (a trailing "\r" is allowed) or, for markers that
    /// carry a label, a space.
    static func isMarker(_ line: String, _ character: Character, size: Int, allowsLabel: Bool = true) -> Bool {
        var rest = line.unicodeScalars[...]
        if rest.last == "\r" { rest = rest.dropLast() }
        let marker = character.unicodeScalars.first!
        guard rest.count >= size, rest.prefix(size).allSatisfy({ $0 == marker }) else { return false }
        let after = rest.dropFirst(size)
        guard let next = after.first else { return true }
        return allowsLabel && next == " "
    }
}
