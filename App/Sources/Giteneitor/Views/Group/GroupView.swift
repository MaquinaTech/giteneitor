import GiteneitorCore
import SwiftUI

/// Result of a bulk action for one repository.
struct GroupResult: Sendable {
    enum State: Sendable { case running, ok, skipped, failed }
    let state: State
    let message: String
}

struct GroupView: View {
    @Environment(AppModel.self) private var model
    let name: String
    @ViewLocalState private var results: [URL: GroupResult] = [:]
    @ViewLocalState private var targetBranch = ""
    @ViewLocalState private var selection: Set<URL> = []
    @ViewLocalState private var running = false
    @ViewLocalState private var confirmSwitch = false

    var body: some View {
        let repos = model.repos(inGroup: name)
        let dominant = dominantBranch(repos)
        VStack(spacing: 0) {
            header(repos, dominant: dominant)
            Divider()
            table(repos, dominant: dominant)
        }
        .navigationTitle(name)
        .navigationSubtitle(String(localized: "\(repos.count) repositories"))
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                Button {
                    run(String(localized: "Fetch"), repos) { repo in
                        try await repo.serialized(String(localized: "Fetching…")) { try await $0.fetch() }
                        return GroupResult(state: .ok, message: String(localized: "Fetched"))
                    }
                } label: {
                    Label("Fetch All", systemImage: "arrow.trianglehead.2.clockwise")
                }
                .disabled(running)
                Button {
                    run(String(localized: "Pull"), repos) { repo in
                        guard repo.canPull else {
                            return GroupResult(state: .skipped, message: repo.operation != nil
                                ? String(localized: "Operation in progress") : String(localized: "No remote branch"))
                        }
                        try await repo.serialized(String(localized: "Pulling…")) { try await $0.pull() }
                        return GroupResult(state: .ok, message: String(localized: "Pulled"))
                    }
                } label: {
                    Label("Pull All", systemImage: "arrow.down").labelStyle(.titleAndIcon)
                }
                .disabled(running)
            }
        }
        .task {
            results = [:]
            await forEachConcurrently(repos, limit: 6) { await $0.loadBranches() }
        }
        .confirmationDialog(
            String(localized: "Switch \(targets(repos).count) repositories to \(cleanTarget)?"),
            isPresented: $confirmSwitch
        ) {
            Button("Switch Branch") { switchAll(repos) }
        } message: {
            Text("Repositories without that branch are skipped. Uncommitted changes go along to the new branch, or the switch fails if they would be overwritten.")
        }
    }

    // MARK: - Header

    private func header(_ repos: [RepoModel], dominant: String?) -> some View {
        let dirty = repos.filter { $0.changeCount > 0 }.count
        let ahead = repos.filter { ($0.head?.ahead ?? 0) > 0 }.count
        let behind = repos.filter { ($0.head?.behind ?? 0) > 0 }.count
        let onDominant = repos.filter { $0.currentBranch == dominant }.count

        return VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                Summary(value: dirty, label: String(localized: "with changes"), icon: "pencil.line", tint: .accentColor)
                Summary(value: ahead, label: String(localized: "to push"), icon: "arrow.up", tint: StatusColor.ahead)
                Summary(value: behind, label: String(localized: "to pull"), icon: "arrow.down", tint: StatusColor.behind)
                if let dominant {
                    Summary(value: onDominant, label: String(localized: "on \(dominant)"), icon: "arrow.triangle.branch",
                            tint: .secondary)
                }
            }

            HStack(spacing: 8) {
                Image(systemName: "arrow.triangle.branch").foregroundStyle(.secondary).accessibilityHidden(true)
                TextField("Branch for all (e.g. feature/login)", text: $targetBranch)
                    .textFieldStyle(.roundedBorder)
                    .frame(maxWidth: 340)
                    .textInputSuggestions {
                        ForEach(suggestions(repos), id: \.self) { name in
                            Text(name).textInputCompletion(name)
                        }
                    }
                    .onSubmit { if !cleanTarget.isEmpty { confirmSwitch = true } }
                Button(selection.isEmpty ? String(localized: "Switch All") : String(localized: "Switch Selected")) {
                    confirmSwitch = true
                }
                .disabled(cleanTarget.isEmpty || running)
                Spacer()
                if running { ProgressView().controlSize(.small) }
            }
        }
        .padding(16)
    }

    // MARK: - Table

    private func table(_ repos: [RepoModel], dominant: String?) -> some View {
        Table(repos, selection: $selection) {
            TableColumn("Repository") { repo in
                HStack(spacing: 6) {
                    Circle()
                        .fill(repo.operation != nil ? StatusColor.conflict : repo.changeCount > 0 ? Color.accentColor : .clear)
                        .frame(width: 6, height: 6)
                        .accessibilityHidden(true)
                    Text(repo.name).fontWeight(.medium)
                }
            }
            // Ideal widths fit the headers (en and es) and a typical branch name in a narrow window.
            .width(min: 110, ideal: 140)
            TableColumn("Branch") { repo in
                HStack(spacing: 4) {
                    Image(systemName: repo.isOnProtectedBranch ? "lock.fill"
                          : repo.currentBranch == nil ? "smallcircle.filled.circle" : "arrow.triangle.branch")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.tertiary)
                        .accessibilityLabel(repo.isOnProtectedBranch ? String(localized: "Protected") : "")
                        .accessibilityHidden(!repo.isOnProtectedBranch)
                    Text(repo.currentBranch ?? repo.branchTitle).lineLimit(1).truncationMode(.middle)
                }
                .foregroundStyle(repo.currentBranch == dominant ? .secondary : .primary)
            }
            .width(min: 120, ideal: 210)
            TableColumn("Changes") { repo in
                if repo.changeCount > 0 {
                    CountBadge(count: repo.changeCount,
                               tint: repo.operation != nil ? StatusColor.conflict : Color.accentColor)
                } else {
                    Text(verbatim: "—").foregroundStyle(.tertiary).accessibilityLabel(String(localized: "No Changes"))
                }
            }
            .width(62)
            TableColumn("Sync") { repo in
                SyncBadge(head: repo.head)
            }
            .width(64)
            // Only once an action for every repository has run: until then it would be empty and take the room
            // the branch names need in a narrow window.
            if running || !results.isEmpty {
                TableColumn("Result") { repo in
                    if let result = results[repo.url] {
                        ResultLabel(result: result)
                    } else if repo.isBusy {
                        ProgressView().controlSize(.mini)
                    }
                }
                .width(min: 84, ideal: 96)
            }
        }
        .contextMenu(forSelectionType: URL.self) { urls in
            if urls.count == 1, let url = urls.first, let repo = model.repo(for: url) {
                Button("Open") { model.selection = .repo(url) }
                Divider()
                OpenInMenuItems(url: url, repo: repo)
            }
        } primaryAction: { urls in
            if let url = urls.first { model.selection = .repo(url) }
        }
    }

    private func dominantBranch(_ repos: [RepoModel]) -> String? {
        Dictionary(grouping: repos.compactMap(\.currentBranch), by: { $0 }).max { $0.value.count < $1.value.count }?.key
    }

    /// Branch names of every repository, the most common first.
    private func suggestions(_ repos: [RepoModel]) -> [String] {
        var counts: [String: Int] = [:]
        for repo in repos {
            for name in Set(repo.branches.map(\.localName)) where name != "HEAD" { counts[name, default: 0] += 1 }
        }
        let names = counts.sorted { $0.value != $1.value ? $0.value > $1.value : $0.key < $1.key }.map(\.key)
        return Array(FuzzyMatcher.filter(names, query: targetBranch, key: { $0 }).prefix(8))
    }

    // MARK: - Actions

    private var cleanTarget: String {
        targetBranch.trimmingCharacters(in: .whitespaces)
    }

    private func targets(_ repos: [RepoModel]) -> [RepoModel] {
        selection.isEmpty ? repos : repos.filter { selection.contains($0.url) }
    }

    private func switchAll(_ repos: [RepoModel]) {
        let name = cleanTarget
        guard !name.isEmpty else { return }
        run(String(localized: "Branch switch"), targets(repos)) { repo in
            guard repo.operation == nil else {
                return GroupResult(state: .skipped, message: String(localized: "Operation in progress"))
            }
            return switch try await repo.serialized(String(localized: "Switching branch…"), { try await $0.switchToBranch(named: name) }) {
            case .switched: GroupResult(state: .ok, message: String(localized: "Now on \(name)"))
            case .alreadyOnBranch: GroupResult(state: .ok, message: String(localized: "Already on it"))
            case .notFound: GroupResult(state: .skipped, message: String(localized: "Branch doesn't exist"))
            }
        }
    }

    private func run(
        _ label: String, _ targets: [RepoModel], _ operation: @escaping @MainActor (RepoModel) async throws -> GroupResult
    ) {
        guard !running else { return }
        running = true
        results = [:]
        for repo in targets { results[repo.url] = GroupResult(state: .running, message: "") }
        Task {
            await model.environmentReady()
            await forEachConcurrently(targets) { repo in
                let result: GroupResult
                do {
                    result = try await operation(repo)
                } catch {
                    let message = (error as? GitError)?.errorDescription ?? error.localizedDescription
                    result = GroupResult(state: .failed, message: message)
                }
                results[repo.url] = result
                await repo.loadBranches()
            }
            running = false
            let failed = targets.filter { results[$0.url]?.state == .failed }.count
            let outcome = failed == 0 ? String(localized: "done in \(targets.count) repositories")
                                      : String(localized: "\(failed) failed")
            model.toast("\(label): \(outcome)", style: failed == 0 ? .success : .warning)
        }
    }
}

/// One number of the group's summary, in a tile.
private struct Summary: View {
    let value: Int
    let label: String
    let icon: String
    let tint: Color

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 5) {
                Image(systemName: icon)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(value > 0 ? tint : .secondary)
                    .accessibilityHidden(true)
                Text(verbatim: "\(value)")
                    .font(.title2.weight(.semibold).monospacedDigit())
                    .foregroundStyle(value > 0 ? AnyShapeStyle(.primary) : AnyShapeStyle(.secondary))
                    .contentTransition(.numericText())
            }
            Text(label)
                .font(.callout)
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.middle)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .frame(minWidth: 96, alignment: .leading)
        .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .accessibilityElement(children: .combine)
    }
}

private struct ResultLabel: View {
    let result: GroupResult

    var body: some View {
        switch result.state {
        case .running:
            ProgressView().controlSize(.mini)
        case .ok:
            Label(result.message, systemImage: "checkmark.circle.fill").foregroundStyle(StatusColor.added)
        case .skipped:
            Label(result.message, systemImage: "minus.circle").foregroundStyle(.secondary)
        case .failed:
            Label(result.message, systemImage: "xmark.octagon.fill").foregroundStyle(StatusColor.removed).help(result.message)
        }
    }
}
