import GiteneitorCore
import SwiftUI

struct CommitBox: View {
    @Environment(AppModel.self) private var model
    @Bindable var repo: RepoModel
    /// Narrow windows get a shorter field.
    var compact = false
    @FocusState private var focused: Bool
    @ViewLocalState private var historyIndex: Int?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let status = repo.status, !status.isClean {
                CommitScope(status: status, blockedReason: repo.commitBlockedReason)
            }
            TextField("Commit message", text: $repo.commitMessage, axis: .vertical)
                .textFieldStyle(.plain)
                .lineLimit(compact ? 1...4 : 3...8)
                .focused($focused)
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
                .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay {
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .strokeBorder(focused ? Color.accentColor.opacity(0.7) : Color.secondary.opacity(0.22),
                                      lineWidth: focused ? 2 : 1)
                }
                .animation(.easeOut(duration: 0.12), value: focused)
                .onKeyPress(.upArrow) { browseHistory(older: true) }
                .onKeyPress(.downArrow) { browseHistory(older: false) }
                .onChange(of: repo.commitMessage) { _, new in
                    if let index = historyIndex, model.settings.commitHistory[safe: index] != new { historyIndex = nil }
                }
                .accessibilityHint("Option-Return adds a new line. Up Arrow in an empty field recalls recent messages.")

            HStack(spacing: 8) {
                historyMenu
                if !firstLine.isEmpty {
                    Text(verbatim: "\(firstLine.count)")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(firstLine.count > 72 ? AnyShapeStyle(StatusColor.modified) : AnyShapeStyle(.tertiary))
                        .help("Length of the first line")
                        .accessibilityLabel("First line: \(firstLine.count) characters")
                }
                Spacer()
                Button(commitTitle) { Task { await repo.commit(andPush: false) } }
                    .help("Commit (⌘↩)")
                    .disabled(!repo.canCommit)
                Button("Commit and Push") { Task { await repo.commit(andPush: true) } }
                    .prominentButton(enabled: repo.canCommitAndPush)
                    .help(repo.isOnProtectedBranch
                          ? String(localized: "Protected branch: pushing asks for confirmation")
                          : String(localized: "Commit and push (⇧⌘↩)"))
            }
            .controlSize(.regular)
        }
        .padding(compact ? 10 : 12)
    }

    private var firstLine: String {
        repo.commitMessage.split(separator: "\n", omittingEmptySubsequences: false).first.map(String.init) ?? ""
    }

    private var commitTitle: String {
        guard let status = repo.status else { return String(localized: "Commit") }
        if status.staged.isEmpty && !status.isClean { return String(localized: "Commit All") }
        return status.staged.isEmpty ? String(localized: "Commit") : String(localized: "Commit (\(status.staged.count))")
    }

    private var historyMenu: some View {
        Menu {
            if model.settings.commitHistory.isEmpty {
                Text("No recent messages")
            }
            ForEach(model.settings.commitHistory.prefix(15), id: \.self) { message in
                Button(message.split(separator: "\n").first.map(String.init) ?? message) {
                    repo.commitMessage = message
                }
            }
        } label: {
            Image(systemName: "clock.arrow.circlepath")
        }
        .menuStyle(.button)
        .buttonStyle(.borderless)
        .menuIndicator(.hidden)
        .fixedSize()
        .help("Recent messages (↑ in the empty field)")
        .accessibilityLabel("Recent messages")
    }

    /// ↑ goes through earlier messages when the field is empty or showing one from the history.
    private func browseHistory(older: Bool) -> KeyPress.Result {
        let history = model.settings.commitHistory
        guard !history.isEmpty, repo.commitMessage.isEmpty || historyIndex != nil else { return .ignored }
        let next: Int? = switch (historyIndex, older) {
        case (nil, true): 0
        case (nil, false): nil
        case (let index?, true): min(index + 1, history.count - 1)
        case (let index?, false): index == 0 ? nil : index - 1
        }
        historyIndex = next
        repo.commitMessage = next.map { history[$0] } ?? ""
        return .handled
    }
}

/// What the commit will contain, so there are no surprises.
private struct CommitScope: View {
    let status: RepoStatus
    let blockedReason: String?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: icon)
                .foregroundStyle(tint)
                .accessibilityHidden(true)
            // Two lines when the column is narrow (or the language long): it says what the commit leaves out.
            Text(message)
                .foregroundStyle(.secondary)
                .lineLimit(2)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(.caption)
        .help(message)
    }

    private var stagedCount: Int { status.staged.count }
    private var outside: Int { status.unstaged.count }

    private var icon: String {
        if blockedReason != nil { return "exclamationmark.triangle.fill" }
        return stagedCount == 0 ? "tray.full.fill" : "checkmark.circle.fill"
    }

    private var tint: Color {
        if blockedReason != nil { return StatusColor.conflict }
        return stagedCount == 0 ? StatusColor.modified : StatusColor.added
    }

    private var message: String {
        if let blockedReason { return blockedReason }
        if stagedCount == 0 {
            return String(localized: "Every change goes in: \(status.changes.count) files")
        }
        let base = String(localized: "\(stagedCount) staged files go in")
        return outside > 0 ? base + " · " + String(localized: "\(outside) unstaged files stay out") : base
    }
}

extension Array {
    subscript(safe index: Int) -> Element? {
        indices.contains(index) ? self[index] : nil
    }
}
