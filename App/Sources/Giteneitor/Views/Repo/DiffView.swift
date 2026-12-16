import AppKit
import GiteneitorCore
import SwiftUI
import UniformTypeIdentifiers

struct DiffView: View {
    @Environment(AppModel.self) private var model
    let repo: RepoModel
    let change: FileChange
    let staged: Bool
    @ViewLocalState private var showAll = false

    /// Above this many lines the user is asked before drawing.
    private static let lineLimit = 50_000

    private var kind: ChangeKind { (staged ? change.staged : change.unstaged) ?? .modified }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            content
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(Color(nsColor: .textBackgroundColor))
        .onChange(of: change.path) { showAll = false }
    }

    private var header: some View {
        HStack(spacing: 8) {
            StatusBadge(kind: kind)
            PathLabel(path: change.path)
                .textSelection(.enabled)
                .layoutPriority(1)
            StageStateChip(staged: staged)
            if let diff = repo.diff, let old = diff.oldMode, let new = diff.newMode, old != new {
                Text(verbatim: "\(old) → \(new)")
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .help("File mode changed")
                    .accessibilityLabel("File mode changed from \(old) to \(new)")
            }
            Spacer(minLength: 8)
            if let diff = repo.diff, diff.lineCount > 0 {
                DiffStat(additions: diff.additions, deletions: diff.deletions)
            }
        }
        .font(.callout)
        .padding(.horizontal, 12)
        .frame(minHeight: 36)
    }

    @ViewBuilder private var content: some View {
        if let diff = repo.diff {
            if diff.isTooLarge {
                ContentUnavailableView {
                    Label("Diff Too Large", systemImage: "text.alignleft")
                } description: {
                    Text("This change is too big to show here.")
                } actions: {
                    openInEditorButton
                }
            } else if diff.isBinary {
                BinaryFileView(url: repo.url.appending(path: change.path), showsFile: !staged && kind != .deleted) {
                    openInEditorButton
                }
            } else if diff.isModeChangeOnly, let old = diff.oldMode, let new = diff.newMode {
                ContentUnavailableView("Only the File Mode Changed", systemImage: "lock.shield",
                                       description: Text(verbatim: "\(old) → \(new)"))
            } else if diff.lineCount == 0, kind == .renamed || kind == .copied, let original = change.originalPath {
                ContentUnavailableView {
                    Label(kind == .renamed ? String(localized: "Renamed Without Changes")
                                           : String(localized: "Copied Without Changes"),
                          systemImage: "arrow.right.doc.on.clipboard")
                } description: {
                    Text(verbatim: "\(original)\n→ \(change.path)")
                        .font(.callout.monospaced())
                }
            } else if diff.lineCount == 0 {
                ContentUnavailableView("No Content Changes", systemImage: "equal",
                                       description: Text("It may be an empty file or a permissions change."))
            } else if diff.lineCount > Self.lineLimit && !showAll {
                ContentUnavailableView {
                    Label("Very Large Diff", systemImage: "text.alignleft")
                } description: {
                    Text("\(diff.lineCount) lines")
                } actions: {
                    // At their own width: the view's narrow action area would cut the editor's name.
                    HStack {
                        Button("Show Anyway") { showAll = true }
                        openInEditorButton
                    }
                    .fixedSize()
                }
            } else {
                DiffTextView(document: diff, fontSize: model.settings.codeFontSize,
                             label: String(localized: "Diff of \(change.path)"))
            }
        } else if let error = repo.diffError {
            ContentUnavailableView {
                Label("Couldn't Load the Diff", systemImage: "exclamationmark.triangle")
            } description: {
                Text(error)
            } actions: {
                Button("Try Again") { repo.refresh(reloadDiff: true) }
            }
        } else if repo.isLoadingDiff {
            ProgressView().controlSize(.small).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            Color.clear
        }
    }

    private var openInEditorButton: some View {
        Button("Open in \(Openers.appName(Openers.editorURL(settings: model.settings)))") {
            Openers.openInEditor(repo.url.appending(path: change.path), settings: model.settings)
        }
    }
}

/// A repository-relative path: the folder in a lighter color, the file name in full.
struct PathLabel: View {
    let path: String

    var body: some View {
        let folder = (path as NSString).deletingLastPathComponent
        HStack(spacing: 0) {
            if !folder.isEmpty {
                Text(verbatim: folder + "/")
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.head)
            }
            Text(verbatim: (path as NSString).lastPathComponent)
                .fontWeight(.semibold)
                .lineLimit(1)
                .truncationMode(.middle)
                .layoutPriority(1)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: path))
    }
}

/// "+12 −3" and five blocks showing the proportion, as in a pull request.
struct DiffStat: View {
    let additions: Int
    let deletions: Int

    var body: some View {
        HStack(spacing: 8) {
            HStack(spacing: 6) {
                Text(verbatim: "+\(additions)").foregroundStyle(StatusColor.added)
                Text(verbatim: "−\(deletions)").foregroundStyle(StatusColor.removed)
            }
            .font(.callout.monospacedDigit().weight(.medium))
            HStack(spacing: 2) {
                ForEach(0..<5, id: \.self) { index in
                    RoundedRectangle(cornerRadius: 1.5, style: .continuous)
                        .fill(color(for: index))
                        .frame(width: 7, height: 7)
                }
            }
        }
        .fixedSize()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(additions) lines added, \(deletions) lines removed")
    }

    private func color(for index: Int) -> AnyShapeStyle {
        let total = additions + deletions
        guard total > 0 else { return AnyShapeStyle(.quaternary) }
        // Every non-zero side gets at least one block.
        var added = Int((Double(additions) / Double(total) * 5).rounded())
        if additions > 0 { added = max(added, 1) }
        if deletions > 0 { added = min(added, 4) }
        if index < added { return AnyShapeStyle(StatusColor.added) }
        return AnyShapeStyle(StatusColor.removed)
    }
}

/// Which version the diff shows: the staged one or the unstaged one on disk.
struct StageStateChip: View {
    let staged: Bool

    var body: some View {
        let tint = staged ? StatusColor.added : StatusColor.modified
        Label(staged ? String(localized: "Staged") : String(localized: "Unstaged"),
              systemImage: staged ? "checkmark.circle.fill" : "circle.dashed")
            .font(.caption.weight(.semibold))
            .foregroundStyle(tint)
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(tint.opacity(0.13), in: Capsule())
            .fixedSize()
    }
}

/// A binary file: a preview when it is an image on disk, else its size and a way to open it.
private struct BinaryFileView<Actions: View>: View {
    let url: URL
    /// The diff is of the file on disk (not of a staged or deleted version).
    let showsFile: Bool
    @ViewBuilder let actions: Actions
    @ViewLocalState private var preview: NSImage?
    @ViewLocalState private var size: Int64?

    var body: some View {
        Group {
            if let preview {
                VStack(spacing: 12) {
                    Image(nsImage: preview)
                        .resizable()
                        .interpolation(preview.size.width < 64 ? .none : .high)
                        .aspectRatio(contentMode: .fit)
                        .frame(maxWidth: min(max(preview.size.width, 96), 520), maxHeight: min(max(preview.size.height, 96), 360))
                        .background(CheckerboardBackground())
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay {
                            RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(.separator)
                        }
                        .accessibilityLabel(Text(verbatim: url.lastPathComponent))
                    Text(details(image: preview))
                        .font(.callout.monospacedDigit())
                        .foregroundStyle(.secondary)
                }
                .padding(24)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ContentUnavailableView {
                    Label("Binary File", systemImage: "doc.zipper")
                } description: {
                    if let size { Text(ByteCountFormatter.string(fromByteCount: size, countStyle: .file)) }
                } actions: {
                    actions
                }
            }
        }
        .task(id: url) { await load() }
    }

    private func details(image: NSImage) -> String {
        let pixels = image.representations.first.map { "\($0.pixelsWide) × \($0.pixelsHigh)" } ?? ""
        let bytes = size.map { ByteCountFormatter.string(fromByteCount: $0, countStyle: .file) }
        return [pixels, bytes].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
    }

    /// Reads the file off the main thread; only images up to 20 MB are previewed.
    private func load() async {
        guard showsFile else { preview = nil; size = nil; return }
        let (data, bytes) = await BinaryFile.read(url)
        size = bytes
        preview = data.flatMap { NSImage(data: $0) }
    }
}

private enum BinaryFile {
    /// The file's size, and its bytes when it is an image (up to 20 MB). Off the main thread.
    @concurrent static func read(_ url: URL) async -> (Data?, Int64?) {
        let bytes = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? NSNumber)?.int64Value
        let isImage = UTType(filenameExtension: url.pathExtension)?.conforms(to: .image) ?? false
        guard isImage, let bytes, bytes < 20_000_000 else { return (nil, bytes) }
        return (try? Data(contentsOf: url), bytes)
    }
}

/// The usual pattern behind transparent images.
private struct CheckerboardBackground: View {
    var body: some View {
        Canvas { context, size in
            let square: CGFloat = 8
            context.fill(Path(CGRect(origin: .zero, size: size)), with: .color(.white))
            for row in 0..<Int((size.height / square).rounded(.up)) {
                for column in 0..<Int((size.width / square).rounded(.up)) where (row + column).isMultiple(of: 2) {
                    let rect = CGRect(x: CGFloat(column) * square, y: CGFloat(row) * square, width: square, height: square)
                    context.fill(Path(rect), with: .color(Color(white: 0.9)))
                }
            }
        }
        .accessibilityHidden(true)
    }
}

// MARK: - Document

/// A diff ready to draw: the whole text (code only) and, per line, its kind and numbers.
/// Built off the main thread; the parsed `FileDiff` is not kept, only a fingerprint to compare reloads.
nonisolated final class DiffDocument: @unchecked Sendable {
    struct Key: Hashable, Sendable {
        let path: String
        let staged: Bool
    }

    enum LineKind: UInt8 { case context, added, removed, hunk, note }

    let key: Key
    let fingerprint: Int
    let isBinary: Bool
    let isTooLarge: Bool
    let oldMode: String?
    let newMode: String?
    let isModeChangeOnly: Bool
    let text: String
    let kinds: [LineKind]
    /// 0 = no number.
    let oldNumbers: [Int]
    let newNumbers: [Int]
    /// UTF-16 offset in `text` where each line starts.
    let lineStarts: [Int]
    let additions: Int
    let deletions: Int
    let maxNumber: Int
    /// The changed part of a line that replaced, or was replaced by, a similar one (absolute range in `text`).
    let emphasis: [Int: NSRange]

    var lineCount: Int { kinds.count }

    init(_ diff: FileDiff, key: Key, fingerprint: Int) {
        self.key = key
        self.fingerprint = fingerprint
        isBinary = diff.isBinary
        isTooLarge = diff.isTooLarge
        oldMode = diff.oldMode
        newMode = diff.newMode
        isModeChangeOnly = diff.isModeChangeOnly
        var lines: [String] = []
        var kinds: [LineKind] = []
        var old: [Int] = []
        var new: [Int] = []
        for hunk in diff.hunks {
            lines.append(hunk.header)
            kinds.append(.hunk)
            old.append(0)
            new.append(0)
            for line in hunk.lines {
                lines.append(line.text)
                let kind: LineKind = switch line.kind {
                case .context: .context
                case .added: .added
                case .removed: .removed
                case .noNewline: .note
                }
                kinds.append(kind)
                old.append(line.oldNumber ?? 0)
                new.append(line.newNumber ?? 0)
            }
        }
        var starts: [Int] = []
        starts.reserveCapacity(lines.count)
        var offset = 0
        for line in lines {
            starts.append(offset)
            offset += line.utf16.count + 1
        }
        text = lines.joined(separator: "\n")
        self.kinds = kinds
        oldNumbers = old
        newNumbers = new
        lineStarts = starts
        additions = kinds.count { $0 == .added }
        deletions = kinds.count { $0 == .removed }
        maxNumber = max(old.max() ?? 0, new.max() ?? 0)
        emphasis = kinds.count <= Self.emphasisLineLimit ? Self.emphasis(lines: lines, kinds: kinds, starts: starts) : [:]
    }

    /// Word highlights are skipped in bigger diffs, which are slow to read line by line anyway.
    private static let emphasisLineLimit = 20_000

    /// Pairs each block of removed lines with the added lines right after it, line by line, and marks what
    /// changed between the two: what is left after the common start and end, widened to whole words. Lines that
    /// have little in common are not marked (the whole line changed).
    private static func emphasis(lines: [String], kinds: [LineKind], starts: [Int]) -> [Int: NSRange] {
        var result: [Int: NSRange] = [:]
        var index = 0
        while index < kinds.count {
            guard kinds[index] == .removed else { index += 1; continue }
            let removedStart = index
            while index < kinds.count, kinds[index] == .removed { index += 1 }
            let addedStart = index
            while index < kinds.count, kinds[index] == .added { index += 1 }
            let pairs = min(addedStart - removedStart, index - addedStart)
            for offset in 0..<pairs {
                let old = removedStart + offset
                let new = addedStart + offset
                guard let (oldRange, newRange) = changedRanges(Array(lines[old].utf16), Array(lines[new].utf16))
                else { continue }
                if oldRange.length > 0 { result[old] = NSRange(location: starts[old] + oldRange.location, length: oldRange.length) }
                if newRange.length > 0 { result[new] = NSRange(location: starts[new] + newRange.location, length: newRange.length) }
            }
        }
        return result
    }

    /// The differing middle of two lines, or `nil` when they share too little for it to help.
    private static func changedRanges(_ a: [UInt16], _ b: [UInt16]) -> (NSRange, NSRange)? {
        guard a.count <= 1_000, b.count <= 1_000, a != b else { return nil }
        var prefix = 0
        while prefix < a.count, prefix < b.count, a[prefix] == b[prefix] { prefix += 1 }
        var suffix = 0
        while suffix < a.count - prefix, suffix < b.count - prefix, a[a.count - 1 - suffix] == b[b.count - 1 - suffix] {
            suffix += 1
        }
        // Leading indentation is not a similarity.
        let indentation = a.prefix { $0 == 0x20 || $0 == 0x09 }.count
        let shorter = min(a.count, b.count)
        guard shorter > 0, prefix + suffix - min(indentation, prefix) >= max(3, shorter / 3) else { return nil }
        /// Grows a non-empty range so that it never cuts a word in two.
        func widen(_ line: [UInt16], _ start: Int, _ end: Int) -> NSRange {
            func isWord(_ unit: UInt16) -> Bool {
                (unit >= 0x30 && unit <= 0x39) || (unit >= 0x41 && unit <= 0x5A) || (unit >= 0x61 && unit <= 0x7A)
                    || unit == 0x5F || unit >= 0x80
            }
            guard end > start else { return NSRange(location: start, length: 0) }
            var start = start
            var end = end
            while start > 0, isWord(line[start - 1]), isWord(line[start]) { start -= 1 }
            while end < line.count, isWord(line[end - 1]), isWord(line[end]) { end += 1 }
            return NSRange(location: start, length: end - start)
        }
        return (widen(a, prefix, a.count - suffix), widen(b, prefix, b.count - suffix))
    }

    /// The document for `diff`, or `previous` itself if the diff did not change (nothing is redrawn).
    /// A missing diff (no changes left) is an empty document.
    @concurrent static func make(_ diff: FileDiff?, key: Key, reusing previous: DiffDocument?) async -> DiffDocument {
        let diff = diff ?? FileDiff(newPath: key.path)
        let fingerprint = diff.hashValue
        if let previous, previous.key == key, previous.fingerprint == fingerprint { return previous }
        return DiffDocument(diff, key: key, fingerprint: fingerprint)
    }

    /// Line that contains UTF-16 offset `index`.
    func line(at index: Int) -> Int {
        var low = 0
        var high = lineStarts.count - 1
        while low < high {
            let mid = (low + high + 1) / 2
            if lineStarts[mid] <= index { low = mid } else { high = mid - 1 }
        }
        return low
    }
}

// MARK: - AppKit view

/// Diff viewer on `NSTextView`: non-contiguous layout (only what is visible is laid out), selection and
/// copying of the code without numbers, and search with ⌘F.
private struct DiffTextView: NSViewRepresentable {
    let document: DiffDocument
    let fontSize: Double
    let label: String

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = NSScrollView()
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = true
        scrollView.autohidesScrollers = true
        scrollView.borderType = .noBorder
        scrollView.drawsBackground = true
        scrollView.backgroundColor = .textBackgroundColor

        let storage = NSTextStorage()
        let layoutManager = NSLayoutManager()
        layoutManager.allowsNonContiguousLayout = true
        storage.addLayoutManager(layoutManager)
        let container = NSTextContainer(size: NSSize(width: CGFloat.greatestFiniteMagnitude, height: .greatestFiniteMagnitude))
        container.widthTracksTextView = false
        container.lineFragmentPadding = 10
        layoutManager.addTextContainer(container)

        let textView = DiffTextNSView(frame: NSRect(origin: .zero, size: scrollView.contentSize), textContainer: container)
        textView.isEditable = false
        textView.isSelectable = true
        textView.isRichText = false
        textView.allowsUndo = false
        textView.drawsBackground = true
        textView.backgroundColor = .textBackgroundColor
        textView.isHorizontallyResizable = true
        textView.isVerticallyResizable = true
        textView.minSize = .zero
        textView.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: .greatestFiniteMagnitude)
        textView.autoresizingMask = [.width, .height]
        textView.textContainerInset = NSSize(width: 0, height: 6)
        textView.usesFindBar = true
        textView.isIncrementalSearchingEnabled = true
        scrollView.documentView = textView

        let ruler = DiffGutterView(textView: textView)
        scrollView.verticalRulerView = ruler
        scrollView.hasVerticalRuler = true
        scrollView.rulersVisible = true

        textView.label = label
        textView.show(document, style: DiffStyle(size: fontSize))
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        guard let textView = scrollView.documentView as? DiffTextNSView else { return }
        textView.label = label
        let style = DiffStyle(size: fontSize)
        guard textView.document !== document || textView.style != style else { return }
        let samePath = textView.document?.key == document.key
        textView.show(document, style: style)
        // Reloading the same file keeps the position; another file starts at the top.
        if !samePath { textView.scroll(.zero) }
    }
}

private struct DiffStyle: Equatable {
    let size: Double

    var font: NSFont { .monospacedSystemFont(ofSize: size, weight: .regular) }
    var gutterFont: NSFont { .monospacedDigitSystemFont(ofSize: max(size - 1, 8), weight: .regular) }
    var lineHeight: CGFloat { (size * 1.5).rounded() }

    var paragraph: NSParagraphStyle {
        let style = NSMutableParagraphStyle()
        style.minimumLineHeight = lineHeight
        style.maximumLineHeight = lineHeight
        return style
    }

    /// Centers the text vertically in the fixed line height.
    var baselineOffset: CGFloat {
        (lineHeight - (font.ascender - font.descender)) / 2
    }

    static func background(_ kind: DiffDocument.LineKind) -> NSColor? {
        switch kind {
        case .added: NSStatusColor.addedLine
        case .removed: NSStatusColor.removedLine
        case .hunk: NSStatusColor.hunkLine
        case .context, .note: nil
        }
    }

    static func gutterBackground(_ kind: DiffDocument.LineKind) -> NSColor? {
        switch kind {
        case .added: NSStatusColor.addedGutter
        case .removed: NSStatusColor.removedGutter
        case .hunk: NSStatusColor.hunkLine
        case .context, .note: nil
        }
    }

    static func wordBackground(_ kind: DiffDocument.LineKind) -> NSColor? {
        switch kind {
        case .added: NSStatusColor.addedWord
        case .removed: NSStatusColor.removedWord
        default: nil
        }
    }
}

private final class DiffTextNSView: NSTextView {
    private(set) var document: DiffDocument?
    private(set) var style = DiffStyle(size: 12)
    var label = ""

    func show(_ document: DiffDocument, style: DiffStyle) {
        self.document = document
        self.style = style
        let text = NSMutableAttributedString(string: document.text, attributes: [
            .font: style.font,
            .foregroundColor: NSColor.textColor,
            .paragraphStyle: style.paragraph,
            .baselineOffset: style.baselineOffset,
        ])
        let secondary: [NSAttributedString.Key: Any] = [.foregroundColor: NSColor.secondaryLabelColor]
        for (index, kind) in document.kinds.enumerated() where kind == .hunk || kind == .note {
            let start = document.lineStarts[index]
            let end = index + 1 < document.lineStarts.count ? document.lineStarts[index + 1] - 1 : text.length
            text.addAttributes(secondary, range: NSRange(location: start, length: end - start))
        }
        textStorage?.setAttributedString(text)
        setSelectedRange(NSRange(location: 0, length: 0))
        (enclosingScrollView?.verticalRulerView as? DiffGutterView)?.documentChanged()
        needsDisplay = true
    }

    override func drawBackground(in rect: NSRect) {
        super.drawBackground(in: rect)
        guard let document, let layoutManager, let textContainer else { return }
        let origin = textContainerOrigin
        enumerateVisibleLines(in: rect) { line, lineRect in
            let kind = document.kinds[line]
            guard let color = DiffStyle.background(kind) else { return }
            color.setFill()
            NSRect(x: rect.minX, y: lineRect.minY, width: rect.width, height: lineRect.height).fill()
            // The words that changed against the paired line.
            if let range = document.emphasis[line], let word = DiffStyle.wordBackground(kind) {
                let glyphs = layoutManager.glyphRange(forCharacterRange: range, actualCharacterRange: nil)
                let bounds = layoutManager.boundingRect(forGlyphRange: glyphs, in: textContainer)
                    .offsetBy(dx: origin.x, dy: 0)
                let box = NSRect(x: bounds.minX - 1, y: lineRect.minY + 1, width: bounds.width + 2, height: lineRect.height - 2)
                word.setFill()
                NSBezierPath(roundedRect: box, xRadius: 3, yRadius: 3).fill()
            }
        }
    }

    /// Calls `body` with each line visible in `rect` and its rectangle in view coordinates.
    func enumerateVisibleLines(in rect: NSRect, _ body: (Int, NSRect) -> Void) {
        guard let document, document.lineCount > 0, let layoutManager, let textContainer else { return }
        let origin = textContainerOrigin
        let containerRect = rect.offsetBy(dx: -origin.x, dy: -origin.y)
        let glyphs = layoutManager.glyphRange(forBoundingRect: containerRect, in: textContainer)
        withoutActuallyEscaping(body) { body in
            layoutManager.enumerateLineFragments(forGlyphRange: glyphs) { fragment, _, _, glyphRange, _ in
                let index = layoutManager.characterIndexForGlyph(at: glyphRange.location)
                body(document.line(at: index), fragment.offsetBy(dx: origin.x, dy: origin.y))
            }
        }
    }

    // MARK: Accessibility

    override func accessibilityLabel() -> String? { label }

    override func accessibilityHelp() -> String? {
        guard let document else { return nil }
        return String(localized: "\(document.additions) lines added, \(document.deletions) lines removed")
    }

    /// VoiceOver reads which lines were added or removed: the +/− signs only exist in the drawn gutter.
    override func accessibilityString(for range: NSRange) -> String? {
        spoken(range) ?? super.accessibilityString(for: range)
    }

    override func accessibilityAttributedString(for range: NSRange) -> NSAttributedString? {
        spoken(range).map { NSAttributedString(string: $0) } ?? super.accessibilityAttributedString(for: range)
    }

    private func spoken(_ range: NSRange) -> String? {
        guard let document, document.lineCount > 0, range.location >= 0 else { return nil }
        let text = document.text as NSString
        let end = min(range.location + range.length, text.length)
        guard range.location < end else { return nil }
        var result = ""
        var line = document.line(at: range.location)
        var position = range.location
        while position < end, line < document.lineCount {
            let lineEnd = line + 1 < document.lineCount ? document.lineStarts[line + 1] : text.length
            let pieceEnd = min(lineEnd, end)
            if position == document.lineStarts[line] {
                switch document.kinds[line] {
                case .added: result += String(localized: "Added:") + " "
                case .removed: result += String(localized: "Removed:") + " "
                default: break
                }
            }
            result += text.substring(with: NSRange(location: position, length: pieceEnd - position))
            position = pieceEnd
            line += 1
        }
        return result
    }
}

/// Fixed column on the left with the line numbers (old / new) and the +/− sign.
private final class DiffGutterView: NSRulerView {
    private weak var textView: DiffTextNSView?
    private var digitWidth: CGFloat = 7
    private var digits = 3

    init(textView: DiffTextNSView) {
        self.textView = textView
        super.init(scrollView: textView.enclosingScrollView, orientation: .verticalRuler)
        clientView = textView
        updateThickness()
        // The numbers follow the text's vertical scroll.
        if let clip = textView.enclosingScrollView?.contentView {
            clip.postsBoundsChangedNotifications = true
            NotificationCenter.default.addObserver(
                self, selector: #selector(clipViewScrolled), name: NSView.boundsDidChangeNotification, object: clip
            )
        }
    }

    @objc private func clipViewScrolled() {
        needsDisplay = true
    }

    @available(*, unavailable)
    required init(coder: NSCoder) { fatalError() }

    override var isFlipped: Bool { true }

    override func isAccessibilityElement() -> Bool { false }

    func documentChanged() {
        let needed = max(3, String(textView?.document?.maxNumber ?? 0).count)
        let width = ("8" as NSString).size(withAttributes: [.font: textView?.style.gutterFont ?? NSFont.systemFont(ofSize: 11)]).width
        if needed != digits || width != digitWidth {
            digits = needed
            digitWidth = width
            updateThickness()
        }
        needsDisplay = true
    }

    private var numberWidth: CGFloat { CGFloat(digits) * digitWidth + 12 }

    private func updateThickness() {
        ruleThickness = numberWidth * 2 + 16
    }

    override var requiredThickness: CGFloat { ruleThickness }

    // NSRulerView does not clip its drawing by default: without this the background covers nearby views.
    override var wantsDefaultClipping: Bool { true }

    override func draw(_ dirtyRect: NSRect) {
        let rect = dirtyRect.intersection(bounds)
        guard !rect.isEmpty else { return }
        NSGraphicsContext.saveGraphicsState()
        NSBezierPath(rect: bounds).setClip()
        NSColor.textBackgroundColor.setFill()
        rect.fill()
        drawHashMarksAndLabels(in: rect)
        NSGraphicsContext.restoreGraphicsState()
    }

    override func drawHashMarksAndLabels(in rect: NSRect) {
        guard let textView, let document = textView.document else { return }
        let font = textView.style.gutterFont
        let attributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: NSColor.tertiaryLabelColor]
        let changedAttributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: NSColor.secondaryLabelColor]
        let visible = textView.visibleRect
        textView.enumerateVisibleLines(in: visible) { line, lineRect in
            let y = convert(NSPoint(x: 0, y: lineRect.minY), from: textView).y
            let row = NSRect(x: 0, y: y, width: bounds.width, height: lineRect.height)
            guard row.intersects(rect) else { return }
            let kind = document.kinds[line]
            if let color = DiffStyle.gutterBackground(kind) {
                color.setFill()
                row.fill()
            }
            let textY = y + (lineRect.height - font.ascender + font.descender) / 2
            let numberAttributes = kind == .added || kind == .removed ? changedAttributes : attributes
            func drawNumber(_ number: Int, right: CGFloat) {
                guard number > 0 else { return }
                let string = String(number) as NSString
                let width = string.size(withAttributes: numberAttributes).width
                string.draw(at: NSPoint(x: right - width, y: textY), withAttributes: numberAttributes)
            }
            drawNumber(document.oldNumbers[line], right: numberWidth - 6)
            drawNumber(document.newNumbers[line], right: numberWidth * 2 - 6)
            if kind == .added || kind == .removed {
                let marker = (kind == .added ? "+" : "−") as NSString
                marker.draw(at: NSPoint(x: numberWidth * 2 + 2, y: textY), withAttributes: [
                    .font: font,
                    .foregroundColor: kind == .added ? NSStatusColor.added : NSStatusColor.removed,
                ])
            }
        }
        NSColor.separatorColor.setFill()
        NSRect(x: bounds.maxX - 1, y: rect.minY, width: 1, height: rect.height).intersection(bounds).fill()
    }
}
