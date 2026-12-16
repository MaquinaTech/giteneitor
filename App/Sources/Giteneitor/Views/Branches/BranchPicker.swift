import GiteneitorCore
import SwiftUI

/// Local and remote branches without duplicates: a remote one only appears if no local one has its name.
func visibleBranches(_ branches: [Branch], query: String) -> (local: [Branch], remote: [Branch]) {
    let locals = branches.filter { !$0.isRemote }
    let localNames = Set(locals.map(\.name))
    let remotes = branches.filter { $0.isRemote && !localNames.contains($0.localName) && $0.localName != "HEAD" }
    return (
        FuzzyMatcher.filter(locals, query: query, key: \.name),
        FuzzyMatcher.filter(remotes, query: query, key: \.name)
    )
}

/// Why `name` cannot be a branch name (git's `check-ref-format --branch` rules), or `nil` if it can.
func branchNameProblem(_ name: String) -> String? {
    let forbidden = CharacterSet(charactersIn: " ~^:?*[\\").union(.controlCharacters)
    if name.unicodeScalars.contains(where: forbidden.contains) {
        return String(localized: "Branch names can't contain spaces or ~ ^ : ? * [ \\")
    }
    if name.hasPrefix("-") || name.hasPrefix("/") || name.hasSuffix("/") || name.hasSuffix(".")
        || name.hasSuffix(".lock") || name.contains("..") || name.contains("//") || name.contains("@{") || name == "@"
        || name.split(separator: "/").contains(where: { $0.hasPrefix(".") }) {
        return String(localized: "Not a valid branch name")
    }
    return nil
}

struct BranchPicker: View {
    @Environment(AppModel.self) private var model
    let repo: RepoModel
    @ViewLocalState private var query = ""
    @ViewLocalState private var highlighted: Branch.ID?
    @FocusState private var searchFocused: Bool

    var body: some View {
        let (locals, remotes) = visibleBranches(repo.branches, query: query)
        let ordered = locals + remotes
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary).accessibilityHidden(true)
                TextField("Search or create a branch", text: $query)
                    .textFieldStyle(.plain)
                    .focused($searchFocused)
                    .onSubmit { submit(ordered) }
                    .onKeyPress(.downArrow) { move(1, in: ordered) }
                    .onKeyPress(.upArrow) { move(-1, in: ordered) }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 11)
            Divider()

            ScrollViewReader { proxy in
                List(selection: $highlighted) {
                    if !locals.isEmpty {
                        Section("Local") {
                            ForEach(locals) { BranchRow(branch: $0, protected: model.protected.contains($0)) }
                        }
                    }
                    if !remotes.isEmpty {
                        Section("Remote") {
                            ForEach(remotes) { BranchRow(branch: $0, protected: model.protected.contains($0)) }
                        }
                    }
                }
                .listStyle(.inset)
                .contextMenu(forSelectionType: Branch.ID.self) { _ in } primaryAction: { ids in
                    if let id = ids.first, let branch = ordered.first(where: { $0.id == id }) { checkout(branch) }
                }
                .onChange(of: highlighted) { _, id in
                    if let id { proxy.scrollTo(id) }
                }
                .overlay {
                    if !repo.branchesLoaded {
                        ProgressView().controlSize(.small)
                    } else if repo.branches.isEmpty {
                        Text("No branches yet. Make the first commit.").foregroundStyle(.secondary)
                    } else if ordered.isEmpty {
                        Text("No branch matches").foregroundStyle(.secondary)
                    }
                }
            }

            if let newName = newBranchName(existing: repo.branches) {
                Divider()
                VStack(alignment: .leading, spacing: 2) {
                    if let problem = branchNameProblem(newName) {
                        Label(problem, systemImage: "exclamationmark.triangle.fill")
                            .font(.caption)
                            .foregroundStyle(StatusColor.modified)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 5)
                    } else {
                        let start = repo.currentBranch ?? "HEAD"
                        createButton(newName, from: nil, title: String(localized: "Create “\(newName)” from \(start)"))
                        if let base = repo.mergeSourceBranch, let remoteBase = repo.remoteBranchName(base),
                           repo.branches.contains(where: { $0.name == remoteBase }), repo.currentBranch != base {
                            createButton(newName, from: remoteBase,
                                         title: String(localized: "Create “\(newName)” from \(remoteBase)"))
                        }
                    }
                }
                .padding(6)
            }
        }
        .frame(width: 400, height: 440)
        .task {
            searchFocused = true
            await repo.loadRemoteInfo()
            await repo.loadBranches()
        }
        .onChange(of: query) {
            let (locals, remotes) = visibleBranches(repo.branches, query: query)
            // Return switches to the highlighted branch. Only preselect one when the query reads as a search
            // (some branch contains it); a name that only fuzzy-matches is more likely a new branch to create.
            let needle = query.trimmingCharacters(in: .whitespaces)
            let looksLikeSearch = needle.isEmpty
                || repo.branches.contains { $0.name.localizedCaseInsensitiveContains(needle) }
                || newBranchName(existing: repo.branches).map { branchNameProblem($0) != nil } ?? true
            highlighted = looksLikeSearch ? (locals.first?.id ?? remotes.first?.id) : nil
        }
    }

    private func createButton(_ name: String, from start: String?, title: String) -> some View {
        Button {
            model.isBranchPickerPresented = false
            Task { await repo.createBranch(name, from: start) }
        } label: {
            Label {
                // Two lines before cutting: both the new name and where it starts from matter.
                Text(title)
                    .lineLimit(2)
                    .truncationMode(.middle)
                    .fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: "plus.circle.fill")
                    .foregroundStyle(Color.accentColor)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(.horizontal, 8)
        .padding(.vertical, 5)
    }

    /// Name to create when the search does not match a branch exactly.
    private func newBranchName(existing: [Branch]) -> String? {
        let name = query.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: " ", with: "-")
        guard !name.isEmpty, !existing.contains(where: { $0.name == name || $0.localName == name }) else { return nil }
        return name
    }

    private func move(_ delta: Int, in ordered: [Branch]) -> KeyPress.Result {
        guard !ordered.isEmpty else { return .ignored }
        let current = ordered.firstIndex { $0.id == highlighted } ?? (delta > 0 ? -1 : ordered.count)
        highlighted = ordered[max(0, min(ordered.count - 1, current + delta))].id
        return .handled
    }

    private func submit(_ ordered: [Branch]) {
        if let branch = ordered.first(where: { $0.id == highlighted }) {
            checkout(branch)
        } else if newBranchName(existing: repo.branches) == nil, let branch = ordered.first {
            checkout(branch)
        } else if let name = newBranchName(existing: repo.branches), branchNameProblem(name) == nil {
            model.isBranchPickerPresented = false
            Task { await repo.createBranch(name) }
        }
    }

    private func checkout(_ branch: Branch) {
        model.isBranchPickerPresented = false
        guard !branch.isCurrent else { return }
        Task { await repo.checkout(branch) }
    }
}

struct BranchRow: View {
    let branch: Branch
    let protected: Bool

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: icon)
                .foregroundStyle(branch.isCurrent ? Color.accentColor : .secondary)
                .frame(width: 16)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(branch.name)
                    .fontWeight(branch.isCurrent ? .semibold : .regular)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if !branch.subject.isEmpty {
                    Text(branch.subject).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            Spacer(minLength: 4)
            if branch.upstreamGone {
                Label("remote deleted", systemImage: "icloud.slash")
                    .labelStyle(.titleAndIcon)
                    .font(.caption2)
                    .foregroundStyle(StatusColor.modified)
            }
            SyncBadge(ahead: branch.ahead, behind: branch.behind)
            if let date = branch.lastCommitDate {
                Text(date, format: .relative(presentation: .numeric, unitsStyle: .narrow))
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.tertiary)
                    .frame(minWidth: 52, alignment: .trailing)
            }
        }
        .padding(.vertical, 1)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(accessibilityLabel)
    }

    private var accessibilityLabel: String {
        var parts = [branch.name]
        if branch.isCurrent { parts.append(String(localized: "current branch")) }
        if protected { parts.append(String(localized: "protected")) }
        if branch.upstreamGone { parts.append(String(localized: "remote deleted")) }
        if branch.behind > 0 { parts.append(String(localized: "\(branch.behind) commits to pull")) }
        if branch.ahead > 0 { parts.append(String(localized: "\(branch.ahead) commits to push")) }
        if !branch.subject.isEmpty { parts.append(branch.subject) }
        return parts.joined(separator: ", ")
    }

    private var icon: String {
        if branch.isCurrent { return "checkmark" }
        if protected { return "lock.fill" }
        return branch.isRemote ? "cloud" : "arrow.triangle.branch"
    }
}
