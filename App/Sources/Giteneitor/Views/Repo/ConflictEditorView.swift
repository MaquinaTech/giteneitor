import GiteneitorCore
import SwiftUI

/// Block-by-block conflict resolution: your version, the incoming one or both.
struct ConflictEditorView: View {
    @Environment(AppModel.self) private var model
    let repo: RepoModel
    let change: FileChange

    @ViewLocalState private var original: String?
    @ViewLocalState private var file: ConflictFile?
    @ViewLocalState private var choices: [ConflictBlock.Choice?] = []
    @ViewLocalState private var loaded = false
    @ViewLocalState private var confirmResolve = false

    private var path: String { change.path }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if let file, !file.blocks.isEmpty {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 12) {
                        ForEach(Array(segments(of: file).enumerated()), id: \.offset) { _, item in
                            switch item {
                            case .common(let lines):
                                CommonLines(lines: lines, fontSize: model.settings.codeFontSize)
                            case .conflict(let index, let block):
                                ConflictBlockCard(block: block, choice: binding(for: index), number: index + 1,
                                                  fontSize: model.settings.codeFontSize)
                            }
                        }
                    }
                    .padding(16)
                }
                Divider()
                footer
            } else if loaded {
                wholeFileOptions
            } else {
                ProgressView().controlSize(.small).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(Color(nsColor: .textBackgroundColor))
        .task { await load() }
        // The file may be edited elsewhere (the editor button below): pick it up while nothing was chosen.
        .onChange(of: repo.status) {
            if choices.allSatisfy({ $0 == nil }) { Task { await load() } }
        }
        .confirmationDialog("The file still has conflict markers", isPresented: $confirmResolve) {
            Button("Mark as Resolved Anyway", role: .destructive) { Task { await repo.markResolved(path) } }
        } message: {
            Text("The <<<<<<< and >>>>>>> lines would be committed as they are.")
        }
    }

    private var header: some View {
        HStack(spacing: 8) {
            StatusBadge(kind: .conflicted)
            PathLabel(path: path)
                .font(.callout)
                .layoutPriority(1)
            Spacer(minLength: 8)
            if let file, !file.blocks.isEmpty {
                let resolved = choices.compactMap { $0 }.count
                HStack(spacing: 6) {
                    ProgressView(value: Double(resolved), total: Double(max(file.blocks.count, 1)))
                        .progressViewStyle(.linear)
                        .tint(resolved == file.blocks.count ? StatusColor.added : StatusColor.conflict)
                        .frame(width: 56)
                        .accessibilityHidden(true)
                    Text("\(resolved) of \(file.blocks.count) resolved")
                        .font(.callout.monospacedDigit())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                .fixedSize()
                Menu("All") {
                    Button("Use All of My Version") { choices = choices.map { _ in .ours } }
                    Button("Use All of Their Version") { choices = choices.map { _ in .theirs } }
                    Button("Clear Choices") { choices = choices.map { _ in nil } }
                }
                .fixedSize()
                .accessibilityLabel("Choose for all conflicts")
            }
            Button {
                Openers.openInEditor(repo.url.appending(path: path), settings: model.settings)
            } label: {
                Image(systemName: "square.and.pencil")
            }
            .help("Open in the Editor")
            .accessibilityLabel("Open in the Editor")
        }
        .controlSize(.small)
        .padding(.horizontal, 12)
        .frame(minHeight: 36)
    }

    private var footer: some View {
        HStack(spacing: 12) {
            Text("Choose a version for each block. Blocks left without a choice keep their markers.")
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            Button("Save and Mark Resolved") { Task { await save() } }
                .prominentButton(enabled: !choices.contains(where: { $0 == nil }) && !repo.isBusy)
        }
        .padding(12)
    }

    /// Conflicts without markers (a file deleted on one side, binaries…): the whole file is chosen.
    private var wholeFileOptions: some View {
        ContentUnavailableView {
            Label("Whole-File Conflict", systemImage: "doc.badge.ellipsis")
        } description: {
            Text(description)
        } actions: {
            // The two choices in a row and the manual way below them: in one row the three didn't fit a narrow
            // window and were cut off.
            VStack(spacing: 10) {
                HStack { wholeFileChoices }.fixedSize()
                Button("I Resolved It: Mark as Resolved") {
                    Task {
                        if await repo.hasConflictMarkers(path) { confirmResolve = true } else { await repo.markResolved(path) }
                    }
                }
                .buttonStyle(.link)
            }
        }
    }

    @ViewBuilder
    private var wholeFileChoices: some View {
        Button(change.conflict?.oursExists == false
               ? String(localized: "Accept My Deletion") : String(localized: "Use My Version")) {
            Task { await repo.resolve(path, using: .ours) }
        }
        Button(change.conflict?.theirsExists == false
               ? String(localized: "Accept Their Deletion") : String(localized: "Use Their Version")) {
            Task { await repo.resolve(path, using: .theirs) }
        }
    }

    private var description: String {
        switch change.conflict {
        case .deletedByThem: String(localized: "The incoming branch deleted this file and yours changed it.")
        case .deletedByUs: String(localized: "Your branch deleted this file and the incoming one changed it.")
        case .bothDeleted: String(localized: "Both branches deleted this file.")
        default: String(localized: "This conflict has no text blocks (a binary file, or one deleted on one side). Choose which version to keep.")
        }
    }

    /// Reads and parses the file off the main thread.
    private func load() async {
        let text = await RepoModel.read(repo.url.appending(path: path))
        guard text != original || !loaded else { return }
        let parsed = await Self.parse(text)
        original = text
        file = parsed
        choices = Array(repeating: nil, count: parsed?.blocks.count ?? 0)
        loaded = true
    }

    @concurrent private static func parse(_ text: String?) async -> ConflictFile? {
        text.map { ConflictParser.parse($0) }
    }

    /// Writes the chosen versions. If the file changed on disk since it was read (edited in another app),
    /// nothing is written: it is reloaded so that the user checks the choices again.
    private func save() async {
        guard let file else { return }
        let current = await RepoModel.read(repo.url.appending(path: path))
        guard current == original else {
            model.toast(String(localized: "\(change.fileName) changed on disk. It was reloaded: check your choices."),
                        style: .warning)
            loaded = false
            original = nil
            await load()
            return
        }
        await repo.markResolved(path, content: file.resolved(with: choices))
    }

    private func binding(for index: Int) -> Binding<ConflictBlock.Choice?> {
        Binding(
            get: { choices[safe: index] ?? nil },
            set: { if choices.indices.contains(index) { choices[index] = $0 } }
        )
    }

    private enum Item {
        case common([String])
        case conflict(Int, ConflictBlock)
    }

    private func segments(of file: ConflictFile) -> [Item] {
        var index = 0
        return file.segments.map { segment in
            switch segment {
            case .common(let lines):
                return .common(lines)
            case .conflict(let block):
                defer { index += 1 }
                return .conflict(index, block)
            }
        }
    }
}

/// Text shared between conflicts: the edges are shown and the rest is folded.
private struct CommonLines: View {
    let lines: [String]
    let fontSize: Double
    @ViewLocalState private var expanded = false
    private let edge = 3

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if expanded || lines.count <= edge * 2 + 1 {
                code(lines)
            } else {
                code(Array(lines.prefix(edge)))
                Button {
                    expanded = true
                } label: {
                    Label(String(localized: "\(lines.count - edge * 2) lines without conflicts"),
                          systemImage: "arrow.up.and.down.text.horizontal")
                        .font(.caption)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(Color(nsColor: NSStatusColor.hunkLine), in: Capsule())
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .padding(.vertical, 4)
                .padding(.leading, 8)
                .accessibilityHint("Shows the folded lines")
                code(Array(lines.suffix(edge)))
            }
        }
    }

    private func code(_ lines: [String]) -> some View {
        Text(verbatim: lines.joined(separator: "\n"))
            .font(.system(size: fontSize, design: .monospaced))
            .foregroundStyle(.secondary)
            .padding(.leading, 8)
            .textSelection(.enabled)
    }
}

private struct ConflictBlockCard: View {
    let block: ConflictBlock
    @Binding var choice: ConflictBlock.Choice?
    let number: Int
    let fontSize: Double
    @ViewLocalState private var showBase = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: choice == nil ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                    .foregroundStyle(choice == nil ? StatusColor.conflict : StatusColor.added)
                    .contentTransition(.symbolEffect(.replace))
                    .accessibilityHidden(true)
                Text("Conflict \(number)").font(.callout.weight(.semibold))
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                if block.base != nil {
                    Toggle("Show Base", isOn: $showBase).toggleStyle(.button).controlSize(.small)
                }
                Picker("Resolution of conflict \(number)", selection: $choice) {
                    Text("Mine").tag(ConflictBlock.Choice?.some(.ours))
                    Text("Incoming").tag(ConflictBlock.Choice?.some(.theirs))
                    Text("Both").tag(ConflictBlock.Choice?.some(.both))
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .controlSize(.small)
                .fixedSize()
            }
            let mine = Side(title: String(localized: "Your Version"), label: block.oursLabel, lines: block.ours,
                            tint: StatusColor.ahead, selected: choice == .ours || choice == .both) { choice = .ours }
            let incoming = Side(title: String(localized: "Incoming"), label: block.theirsLabel, lines: block.theirs,
                                tint: StatusColor.behind, selected: choice == .theirs || choice == .both) { choice = .theirs }
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: ConflictColumnsLayout.spacing) {
                    header(of: mine)
                    header(of: incoming)
                }
                columns([mine, incoming])
            }
            if showBase, let base = block.base {
                let side = Side(title: String(localized: "Base"), label: "", lines: base, tint: .gray, selected: false, pick: nil)
                VStack(alignment: .leading, spacing: 5) {
                    header(of: side)
                    columns([side])
                }
            }
        }
        .padding(12)
        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder((choice == nil ? StatusColor.conflict : Color.secondary).opacity(choice == nil ? 0.35 : 0.15))
        }
        .animation(.snappy(duration: 0.18), value: choice)
    }

    /// One version of the block: what it shows and what choosing it does.
    private struct Side {
        let title: String
        let label: String
        let lines: [String]
        let tint: Color
        let selected: Bool
        let pick: (() -> Void)?
    }

    /// Past this many lines a side is one wrapped text: the rows aren't paired, but a huge block stays light.
    private static let pairedLineLimit = 300

    private func header(of side: Side) -> some View {
        HStack(spacing: 5) {
            Circle().fill(side.tint).frame(width: 7, height: 7)
            Text(side.title).font(.caption.weight(.semibold))
            if !side.label.isEmpty {
                Text(verbatim: side.label).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
            }
            Spacer(minLength: 0)
            if side.selected {
                Image(systemName: "checkmark").font(.caption2.weight(.bold)).foregroundStyle(side.tint)
            }
        }
        .frame(maxWidth: .infinity)
        .contentShape(Rectangle())
        .onTapGesture { side.pick?() }
        // The column below is the accessible element, with this title.
        .accessibilityHidden(true)
    }

    /// The sides next to each other. Long lines wrap; line N of every side starts at the same height, so the
    /// versions stay comparable line by line. A number marks where each line starts: a wrapped line's
    /// continuation has none.
    private func columns(_ sides: [Side]) -> some View {
        let paired = sides.allSatisfy { $0.lines.count <= Self.pairedLineLimit }
        let rows = paired ? (sides.map(\.lines.count).max() ?? 0) : 1
        let digits = String(max(rows, 1)).count
        return ConflictColumnsLayout(columns: sides.count) {
            ForEach(sides.indices, id: \.self) { index in
                let side = sides[index]
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(side.tint.opacity(side.selected ? 0.14 : 0.05))
                    .overlay {
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .strokeBorder(side.selected ? side.tint.opacity(0.8) : Color.secondary.opacity(0.18),
                                          lineWidth: side.selected ? 1.5 : 1)
                    }
                    .contentShape(Rectangle())
                    .onTapGesture { side.pick?() }
                    .accessibilityElement()
                    .accessibilityLabel(Text(verbatim: [side.title, side.label].filter { !$0.isEmpty }.joined(separator: ", ")))
                    .accessibilityValue(Text(verbatim: side.lines.isEmpty ? String(localized: "(empty)")
                                                                          : side.lines.joined(separator: "\n")))
                    .accessibilityAddTraits(side.selected ? [.isSelected] : [])
                    .accessibilityAction(named: Text("Choose \(side.title)")) { side.pick?() }
            }
            ForEach(0..<rows, id: \.self) { row in
                ForEach(sides.indices, id: \.self) { index in
                    cell(sides[index], row: row, paired: paired, digits: digits)
                }
            }
        }
    }

    @ViewBuilder
    private func cell(_ side: Side, row: Int, paired: Bool, digits: Int) -> some View {
        let code = Font.system(size: fontSize, design: .monospaced)
        Group {
            if side.lines.isEmpty {
                if row == 0 { Text("(empty)").font(code).foregroundStyle(.secondary) } else { Color.clear.frame(height: 0) }
            } else if !paired {
                Text(verbatim: side.lines.joined(separator: "\n")).font(code)
            } else if row < side.lines.count {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(verbatim: String(row + 1))
                        .font(.system(size: max(9, fontSize - 2), design: .monospaced))
                        .foregroundStyle(.tertiary)
                        .frame(width: CGFloat(digits) * max(9, fontSize - 2) * 0.62, alignment: .trailing)
                    Text(verbatim: side.lines[row].isEmpty ? " " : side.lines[row]).font(code)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            } else {
                Color.clear.frame(height: 0)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .textSelection(.enabled)
        .onTapGesture { side.pick?() }
        .accessibilityHidden(true)
    }
}

/// Columns of equal width, each with its background (the first `columns` subviews), then the cells row by
/// row: every row is as tall as its tallest cell, so the columns' lines stay level.
private struct ConflictColumnsLayout: Layout {
    static let spacing: CGFloat = 10
    let columns: Int
    private let insets = EdgeInsets(top: 8, leading: 8, bottom: 8, trailing: 10)

    private func columnWidth(_ width: CGFloat) -> CGFloat {
        max(40, (width - Self.spacing * CGFloat(columns - 1)) / CGFloat(columns))
    }

    private func rowHeights(width: CGFloat, subviews: Subviews) -> [CGFloat] {
        let textWidth = max(20, columnWidth(width) - insets.leading - insets.trailing)
        let cells = Array(subviews.dropFirst(columns))
        return stride(from: 0, to: cells.count, by: columns).map { start in
            cells[start..<min(start + columns, cells.count)]
                .map { $0.sizeThatFits(ProposedViewSize(width: textWidth, height: nil)).height }
                .max() ?? 0
        }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? 480
        let height = rowHeights(width: width, subviews: subviews).reduce(0, +) + insets.top + insets.bottom
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let column = columnWidth(bounds.width)
        let textWidth = max(20, column - insets.leading - insets.trailing)
        let x = { (index: Int) in bounds.minX + CGFloat(index) * (column + Self.spacing) }
        for index in 0..<min(columns, subviews.count) {
            subviews[index].place(at: CGPoint(x: x(index), y: bounds.minY), anchor: .topLeading,
                                  proposal: ProposedViewSize(width: column, height: bounds.height))
        }
        var y = bounds.minY + insets.top
        let cells = Array(subviews.dropFirst(columns))
        for (row, height) in rowHeights(width: bounds.width, subviews: subviews).enumerated() {
            for index in 0..<columns where row * columns + index < cells.count {
                cells[row * columns + index].place(at: CGPoint(x: x(index) + insets.leading, y: y), anchor: .topLeading,
                                                   proposal: ProposedViewSize(width: textWidth, height: height))
            }
            y += height
        }
    }
}
