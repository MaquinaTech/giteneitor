import GiteneitorCore
import SwiftUI

struct ChangesListView: View {
    @Environment(AppModel.self) private var model
    @Bindable var repo: RepoModel
    @ViewLocalState private var pendingDiscard: [FileChange] = []
    @ViewLocalState private var pendingResolve: String?

    /// Rows drawn per section; a huge untracked tree would otherwise make the list slow.
    private static let rowLimit = 2_000

    var body: some View {
        let status = repo.status ?? RepoStatus()
        List(selection: $repo.selection) {
            if !status.conflicted.isEmpty {
                Section {
                    ForEach(status.conflicted.prefix(Self.rowLimit), id: \.conflictRowID) { change in
                        FileRow(repo: repo, change: change, state: .conflicted, kind: .conflicted)
                            .tag(FileSelection(path: change.path, staged: false))
                            .listRowSeparator(.hidden)
                    }
                    MoreRow(total: status.conflicted.count, limit: Self.rowLimit)
                } header: {
                    SectionHeader(kind: .conflicts, count: status.conflicted.count)
                }
            }
            if !status.isClean {
                Section {
                    if status.staged.isEmpty {
                        EmptyStagedRow(hasConflicts: !status.conflicted.isEmpty)
                            .listRowSeparator(.hidden)
                    }
                    ForEach(status.staged.prefix(Self.rowLimit), id: \.stagedRowID) { change in
                        FileRow(repo: repo, change: change, state: .staged, kind: change.staged ?? .modified)
                            .tag(FileSelection(path: change.path, staged: true))
                            .listRowSeparator(.hidden)
                    }
                    MoreRow(total: status.staged.count, limit: Self.rowLimit)
                } header: {
                    SectionHeader(kind: .staged, count: status.staged.count,
                                  action: status.staged.isEmpty ? nil : String(localized: "Unstage All")) {
                        Task { await repo.unstageAll() }
                    }
                }
            }
            if !status.unstaged.isEmpty {
                Section {
                    ForEach(status.unstaged.prefix(Self.rowLimit), id: \.unstagedRowID) { change in
                        FileRow(
                            repo: repo, change: change,
                            state: status.isPartiallyStaged(change) ? .partiallyStaged : .unstaged,
                            kind: change.unstaged ?? .modified
                        )
                        .tag(FileSelection(path: change.path, staged: false))
                        .listRowSeparator(.hidden)
                    }
                    MoreRow(total: status.unstaged.count, limit: Self.rowLimit)
                } header: {
                    SectionHeader(kind: .unstaged, count: status.unstaged.count, action: String(localized: "Stage All")) {
                        Task { await repo.stageAll() }
                    }
                }
            }
        }
        .animation(status.changes.count < 300 ? .snappy(duration: 0.22) : nil, value: status.changes)
        .listStyle(.inset)
        .environment(\.defaultMinListRowHeight, 26)
        .scrollContentBackground(.hidden)
        .overlay {
            if repo.status == nil {
                ProgressView().controlSize(.small)
            } else if status.isClean {
                VStack(spacing: 6) {
                    Image(systemName: "checkmark.circle").font(.title2).accessibilityHidden(true)
                    Text("No Changes")
                }
                .foregroundStyle(.secondary)
            }
        }
        .contextMenu(forSelectionType: FileSelection.self) { items in
            menu(for: items, status: status)
        } primaryAction: { items in
            toggle(items)
        }
        .onKeyPress(.space) {
            toggle(repo.selection)
            return .handled
        }
        .accessibilityLabel("Changes")
        .confirmationDialog(
            pendingDiscard.count == 1
                ? String(localized: "Discard the changes to \(pendingDiscard[0].fileName)?")
                : String(localized: "Discard changes in \(pendingDiscard.count) files?"),
            isPresented: Binding(get: { !pendingDiscard.isEmpty }, set: { if !$0 { pendingDiscard = [] } })
        ) {
            Button("Discard", role: .destructive) {
                let changes = pendingDiscard
                Task { await repo.discard(changes) }
            }
        } message: {
            Text("This can't be undone. New files will be deleted.")
        }
        .confirmationDialog(
            "The file still has conflict markers",
            isPresented: Binding(get: { pendingResolve != nil }, set: { if !$0 { pendingResolve = nil } })
        ) {
            Button("Mark as Resolved Anyway", role: .destructive) {
                if let path = pendingResolve { Task { await repo.markResolved(path) } }
            }
        } message: {
            Text("The <<<<<<< and >>>>>>> lines would be committed as they are.")
        }
    }

    /// Stages what is unstaged and unstages what is staged. Conflicts are left alone: they are resolved in
    /// the conflict editor.
    private func toggle(_ items: Set<FileSelection>) {
        let conflicted = Set(repo.status?.conflicted.map(\.path) ?? [])
        let toStage = items.filter { !$0.staged && !conflicted.contains($0.path) }.map(\.path)
        let toUnstage = items.filter(\.staged).map(\.path)
        Task {
            if !toStage.isEmpty { await repo.stage(toStage) }
            if !toUnstage.isEmpty { await repo.unstage(toUnstage) }
        }
    }

    private func markResolved(_ path: String) {
        Task {
            if await repo.hasConflictMarkers(path) {
                pendingResolve = path
            } else {
                await repo.markResolved(path)
            }
        }
    }

    @ViewBuilder
    private func menu(for items: Set<FileSelection>, status: RepoStatus) -> some View {
        let changes = items.compactMap { item in status.changes.first { $0.path == item.path } }
        let conflicted = changes.filter(\.isConflicted)
        if conflicted.count == 1, let change = conflicted.first {
            Button(change.conflict?.oursExists == false ? String(localized: "Accept My Deletion") : String(localized: "Use My Version")) {
                Task { await repo.resolve(change.path, using: .ours) }
            }
            Button(change.conflict?.theirsExists == false ? String(localized: "Accept Their Deletion") : String(localized: "Use Their Version")) {
                Task { await repo.resolve(change.path, using: .theirs) }
            }
            Button("Mark as Resolved") { markResolved(change.path) }
            Divider()
        } else if conflicted.isEmpty {
            if items.contains(where: { !$0.staged }) {
                Button("Stage") { Task { await repo.stage(items.filter { !$0.staged }.map(\.path)) } }
            }
            if items.contains(where: \.staged) {
                Button("Unstage") { Task { await repo.unstage(items.filter(\.staged).map(\.path)) } }
            }
            let discardable = items.filter { !$0.staged }.compactMap { item in changes.first { $0.path == item.path } }
            if !discardable.isEmpty {
                Button("Discard Changes…", role: .destructive) { pendingDiscard = discardable }
            }
            Divider()
        }
        if let first = changes.first {
            let fileURL = repo.url.appending(path: first.path)
            Button("Open in \(Openers.appName(Openers.editorURL(settings: model.settings)))") {
                Openers.openInEditor(fileURL, settings: model.settings)
            }
            Button("Show in Finder") { Openers.revealInFinder(fileURL) }
            Button(changes.count == 1 ? String(localized: "Copy Path") : String(localized: "Copy Paths")) {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(changes.map(\.path).joined(separator: "\n"), forType: .string)
            }
        }
    }
}

/// "And 1,234 more" at the end of a section that was cut at `limit` rows.
private struct MoreRow: View {
    let total: Int
    let limit: Int

    var body: some View {
        if total > limit {
            Text("And \(total - limit) more files")
                .font(.caption)
                .foregroundStyle(.secondary)
                .selectionDisabled()
                .listRowSeparator(.hidden)
        }
    }
}

private struct SectionHeader: View {
    enum Kind { case conflicts, staged, unstaged }

    let kind: Kind
    let count: Int
    var action: String?
    var perform: (() -> Void)?

    var body: some View {
        HStack(spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: count == 0 && kind == .staged ? "circle" : icon)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(count == 0 ? Color.secondary : tint)
                    .accessibilityHidden(true)
                Text(title)
                    .foregroundStyle(.primary)
                CountBadge(count: count, tint: count > 0 && kind != .unstaged ? tint : nil)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: "\(title), \(String(localized: "\(count) files"))"))
            .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 4)
            if let action, let perform {
                Button(action, action: perform)
                    .buttonStyle(.plain)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(Color.accentColor)
            }
        }
        .font(.subheadline.weight(.semibold))
        .padding(.top, 4)
    }

    private var title: String {
        switch kind {
        case .conflicts: String(localized: "Conflicts")
        case .staged: String(localized: "Staged for Commit")
        case .unstaged: String(localized: "Unstaged")
        }
    }

    private var icon: String {
        switch kind {
        case .conflicts: "exclamationmark.triangle.fill"
        case .staged: "checkmark.circle.fill"
        case .unstaged: "circle.dashed"
        }
    }

    private var tint: Color {
        switch kind {
        case .conflicts: StatusColor.conflict
        case .staged: StatusColor.added
        case .unstaged: StatusColor.modified
        }
    }
}

/// Empty "Staged" section: makes clear what the commit will include.
private struct EmptyStagedRow: View {
    let hasConflicts: Bool

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "tray")
                .foregroundStyle(.tertiary)
                .frame(width: 16)
                .accessibilityHidden(true)
            Text(hasConflicts
                 ? String(localized: "Nothing staged. Resolve the conflicts to continue.")
                 : String(localized: "Nothing staged: the commit will include every change. Check ○ to pick files."))
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.vertical, 4)
        .selectionDisabled()
    }
}

struct FileRow: View {
    enum State { case staged, unstaged, partiallyStaged, conflicted }

    let repo: RepoModel
    let change: FileChange
    let state: State
    let kind: ChangeKind
    @ViewLocalState private var isHovering = false

    var body: some View {
        HStack(spacing: 8) {
            StageToggle(state: state, isHovering: isHovering) {
                Task {
                    if state == .staged { await repo.unstage([change.path]) } else { await repo.stage([change.path]) }
                }
            }
            StatusBadge(kind: kind)
            VStack(alignment: .leading, spacing: 0) {
                Text(change.fileName)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if !directory.isEmpty {
                    Text(directory)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.head)
                }
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: 4)
        }
        .padding(.vertical, 2)
        .contentShape(Rectangle())
        .onHover { isHovering = $0 }
        .help(change.originalPath.map { "\($0) → \(change.path)" } ?? change.path)
    }

    private var directory: String {
        if let original = change.originalPath, kind == .renamed || kind == .copied {
            return String(localized: "from \(original)")
        }
        return (change.path as NSString).deletingLastPathComponent
    }
}

/// Staging checkbox: green ✓ if it goes into the commit, ○ if not, half circle if only part of it.
private struct StageToggle: View {
    let state: FileRow.State
    let isHovering: Bool
    let action: () -> Void

    var body: some View {
        if state == .conflicted {
            Color.clear.frame(width: 16, height: 16).accessibilityHidden(true)
        } else {
            Button(action: action) {
                Image(systemName: symbol)
                    .font(.system(size: 15))
                    .foregroundStyle(color)
                    .frame(width: 16, height: 16)
                    .contentTransition(.symbolEffect(.replace))
            }
            .buttonStyle(.plain)
            .help(help)
            .accessibilityLabel(label)
            .accessibilityHint(help)
        }
    }

    private var symbol: String {
        switch state {
        case .staged: "checkmark.circle.fill"
        case .partiallyStaged: "circle.lefthalf.filled"
        case .unstaged, .conflicted: isHovering ? "plus.circle" : "circle"
        }
    }

    private var color: Color {
        switch state {
        case .staged: StatusColor.added
        case .partiallyStaged: StatusColor.modified
        case .unstaged, .conflicted: isHovering ? Color.accentColor : Color.secondary.opacity(0.7)
        }
    }

    private var label: String {
        switch state {
        case .staged: String(localized: "Staged")
        case .partiallyStaged: String(localized: "Partially staged")
        case .unstaged, .conflicted: String(localized: "Unstaged")
        }
    }

    private var help: String {
        switch state {
        case .staged: String(localized: "Staged for commit. Click to unstage it.")
        case .partiallyStaged: String(localized: "Part of it is staged. Click to stage the rest.")
        case .unstaged, .conflicted: String(localized: "Not staged. Click to stage it.")
        }
    }
}

/// The change's letter (M, A, D, R…) in its color.
struct StatusBadge: View {
    let kind: ChangeKind
    @Environment(\.backgroundProminence) private var prominence

    var body: some View {
        let onSelection = prominence == .increased
        Text(verbatim: kind.letter)
            .font(.system(size: 10, weight: .bold, design: .rounded))
            .foregroundStyle(onSelection ? AnyShapeStyle(.white) : AnyShapeStyle(color))
            .frame(width: 18, height: 18)
            .background(onSelection ? AnyShapeStyle(.white.opacity(0.22)) : AnyShapeStyle(color.opacity(0.14)),
                        in: RoundedRectangle(cornerRadius: 5, style: .continuous))
            .help(kind.displayName)
            .accessibilityLabel(kind.displayName)
    }

    private var color: Color { StatusColor.of(kind) }
}

extension ChangeKind {
    var displayName: String {
        switch self {
        case .modified: String(localized: "Modified")
        case .added: String(localized: "Added")
        case .deleted: String(localized: "Deleted")
        case .renamed: String(localized: "Renamed")
        case .copied: String(localized: "Copied")
        case .typeChanged: String(localized: "Type changed")
        case .untracked: String(localized: "New")
        case .conflicted: String(localized: "Conflicted")
        }
    }
}

/// Row identities: a partially staged file is listed twice (staged and unstaged) and the list must not
/// mistake one row for the other.
private extension FileChange {
    var conflictRowID: String { "c:" + path }
    var stagedRowID: String { "s:" + path }
    var unstagedRowID: String { "u:" + path }
}
