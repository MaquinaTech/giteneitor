import AppKit
import GiteneitorCore
import SwiftUI

/// Semantic colors for git states, used the same way on every screen.
///
/// Each one has a darker light-appearance variant and a lighter dark-appearance one, so that the color works as
/// text (counts, letters, chips) with a contrast of at least 4.5:1 on the window background in both appearances;
/// the system green and orange don't reach 3:1 on white.
enum StatusColor {
    /// Added lines and files, staged files.
    static let added = Color(nsColor: NSStatusColor.added)
    /// Removed lines, deleted files, errors.
    static let removed = Color(nsColor: NSStatusColor.removed)
    /// Modified files, partly staged files, warnings.
    static let modified = Color(nsColor: NSStatusColor.modified)
    /// Renamed and copied files.
    static let renamed = Color(nsColor: NSStatusColor.renamed)
    /// Conflicts and operations stopped half-way.
    static let conflict = Color(nsColor: NSStatusColor.conflict)
    /// Commits to push, and "your version" in a conflict.
    static let ahead = Color(nsColor: NSStatusColor.ahead)
    /// Commits to pull, and the incoming version in a conflict.
    static let behind = Color(nsColor: NSStatusColor.behind)

    static func of(_ kind: ChangeKind) -> Color {
        switch kind {
        case .added, .untracked: added
        case .deleted: removed
        case .modified, .typeChanged: modified
        case .renamed, .copied: renamed
        case .conflicted: conflict
        }
    }
}

/// The AppKit side of `StatusColor`, plus the diff's backgrounds.
enum NSStatusColor {
    static let added = adaptive(light: 0x1A7F37, dark: 0x3FB950)
    static let removed = adaptive(light: 0xCF222E, dark: 0xF85149)
    static let modified = adaptive(light: 0x9A6700, dark: 0xD29922)
    static let renamed = adaptive(light: 0x0969DA, dark: 0x58A6FF)
    static let conflict = adaptive(light: 0xBF3989, dark: 0xDB61A2)
    static let ahead = adaptive(light: 0x0969DA, dark: 0x58A6FF)
    static let behind = adaptive(light: 0x8250DF, dark: 0xA371F7)

    // Diff lines: a light wash for the line, a stronger one for the gutter and the changed words.
    static let addedLine = adaptive(light: 0xE6FFEC, dark: 0x2EA043, darkAlpha: 0.16)
    static let addedGutter = adaptive(light: 0xCCFFD8, dark: 0x3FB950, darkAlpha: 0.28)
    static let addedWord = adaptive(light: 0xABF2BC, dark: 0x2EA043, darkAlpha: 0.45)
    static let removedLine = adaptive(light: 0xFFEBE9, dark: 0xF85149, darkAlpha: 0.12)
    static let removedGutter = adaptive(light: 0xFFD7D5, dark: 0xF85149, darkAlpha: 0.28)
    static let removedWord = adaptive(light: 0xFFC1BA, dark: 0xF85149, darkAlpha: 0.42)
    static let hunkLine = adaptive(light: 0xDDF4FF, dark: 0x388BFD, darkAlpha: 0.12)

    /// A color with one value per appearance (`0xRRGGBB`).
    static func adaptive(light: Int, dark: Int, lightAlpha: CGFloat = 1, darkAlpha: CGFloat = 1) -> NSColor {
        NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            let value = isDark ? dark : light
            return NSColor(srgbRed: CGFloat((value >> 16) & 0xFF) / 255, green: CGFloat((value >> 8) & 0xFF) / 255,
                           blue: CGFloat(value & 0xFF) / 255, alpha: isDark ? darkAlpha : lightAlpha)
        }
    }
}

/// A number in a capsule: changed files, files in a section, dirty repositories.
struct CountBadge: View {
    let count: Int
    /// `nil` for a neutral badge.
    var tint: Color?
    @Environment(\.backgroundProminence) private var prominence

    var body: some View {
        Text(verbatim: "\(count)")
            .font(.caption2.monospacedDigit().weight(.semibold))
            .foregroundStyle(foreground)
            .padding(.horizontal, 6)
            .frame(minWidth: 18, minHeight: 16)
            .background(background, in: Capsule())
            .fixedSize()
    }

    /// On a selected row of a focused list the background is the accent color: no colored text on it.
    private var onSelection: Bool { prominence == .increased }

    private var foreground: AnyShapeStyle {
        if onSelection { return AnyShapeStyle(.white) }
        return tint.map { AnyShapeStyle($0) } ?? AnyShapeStyle(.secondary)
    }

    private var background: AnyShapeStyle {
        if onSelection { return AnyShapeStyle(.white.opacity(0.22)) }
        return tint.map { AnyShapeStyle($0.opacity(0.14)) } ?? AnyShapeStyle(.quaternary)
    }
}

extension View {
    /// The main action's button: prominent while it can be used, a plain bordered button while it can't.
    /// A disabled `.borderedProminent` button keeps much of its accent fill in dark mode and reads as enabled.
    @ViewBuilder
    func prominentButton(enabled: Bool) -> some View {
        if enabled {
            buttonStyle(.borderedProminent)
        } else {
            buttonStyle(.bordered).disabled(true)
        }
    }
}
