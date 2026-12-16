import GiteneitorCore
import SwiftUI

/// "Merge Branch…": merges another branch into the current one.
struct MergeSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let repo: RepoModel
    @ViewLocalState private var query = ""
    @ViewLocalState private var selected: Branch.ID?
    @ViewLocalState private var fetchFirst = true
    /// Return in the search field and the default button may both fire: merge only once.
    @ViewLocalState private var submitted = false
    @FocusState private var searchFocused: Bool

    private var candidates: [Branch] {
        FuzzyMatcher.filter(repo.branches.filter { !$0.isCurrent && $0.localName != "HEAD" }, query: query, key: \.name)
    }

    var body: some View {
        let candidates = candidates
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: "arrow.triangle.merge")
                    .font(.title2.weight(.medium))
                    .foregroundStyle(Color.accentColor)
                    .frame(width: 40, height: 40)
                    .background(Color.accentColor.opacity(0.12), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Merge into \(repo.branchTitle)").font(.headline)
                    Text("The chosen branch is merged into your current branch.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                }
            }

            TextField("Search branches", text: $query)
                .textFieldStyle(.roundedBorder)
                .focused($searchFocused)
                .onSubmit(merge)

            List(candidates, selection: $selected) { branch in
                BranchRow(branch: branch, protected: model.protected.contains(branch))
            }
            .listStyle(.bordered)
            .frame(height: 260)
            .contextMenu(forSelectionType: Branch.ID.self) { _ in } primaryAction: { _ in merge() }
            .overlay {
                if repo.branchesLoaded && candidates.isEmpty {
                    Text("No branch matches").foregroundStyle(.secondary)
                }
            }

            Toggle("Fetch first", isOn: $fetchFirst)

            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                Button("Merge") { merge() }
                    .keyboardShortcut(.defaultAction)
                    .prominentButton(enabled: chosen(in: candidates) != nil)
            }
        }
        .padding(20)
        .frame(width: 460)
        // The selection always points at a visible branch: typing a search never leaves a hidden one chosen.
        .onChange(of: query) {
            let visible = self.candidates
            if !visible.contains(where: { $0.id == selected }) { selected = visible.first?.id }
        }
        .task {
            fetchFirst = model.settings.fetchBeforeMerge
            searchFocused = true
            preselect()
            await repo.loadRemoteInfo()
            await repo.loadBranches()
            preselect()
        }
    }

    /// Preselects the configured merge source (or the remote's default branch) on the main remote, or the local
    /// branch of that name, unless the user already chose.
    private func preselect() {
        guard selected == nil, let source = repo.mergeSourceBranch else { return }
        let visible = candidates
        let remote = repo.remoteBranchName(source)
        selected = (visible.first { $0.name == remote } ?? visible.first { $0.name == source })?.id
    }

    /// The selected branch, only if it is among those on screen.
    private func chosen(in candidates: [Branch]) -> Branch? {
        candidates.first { $0.id == selected }
    }

    private func merge() {
        guard !submitted else { return }
        let candidates = candidates
        guard let branch = chosen(in: candidates) ?? (selected == nil ? candidates.first : nil) else { return }
        submitted = true
        model.settings.fetchBeforeMerge = fetchFirst
        dismiss()
        Task { await repo.merge(branch.name, fetchFirst: fetchFirst) }
    }
}
