import GiteneitorCore
import SwiftUI

struct PaletteItem: Identifiable {
    let id: String
    let title: String
    var subtitle: String = ""
    let icon: String
    let perform: () -> Void
}

/// ⌘K: find repositories, groups, branches and actions from the keyboard.
struct CommandPalette: View {
    @Environment(AppModel.self) private var model
    @ViewLocalState private var query = ""
    @ViewLocalState private var highlighted = 0
    @FocusState private var focused: Bool

    /// Rows drawn; the arrows and Return never go past them.
    private static let shownLimit = 60

    var body: some View {
        let items = Array(FuzzyMatcher.filter(allItems, query: query) { $0.title + " " + $0.subtitle }.prefix(Self.shownLimit))
        ZStack(alignment: .top) {
            Color.black.opacity(0.12)
                .ignoresSafeArea()
                .onTapGesture { close() }
                .accessibilityHidden(true)

            VStack(spacing: 0) {
                HStack(spacing: 10) {
                    Image(systemName: "magnifyingglass")
                        .font(.title3)
                        .foregroundStyle(.secondary)
                        .accessibilityHidden(true)
                    TextField("Repository, branch or action…", text: $query)
                        .textFieldStyle(.plain)
                        .font(.title3)
                        .focused($focused)
                        .onSubmit { run(items) }
                        .onKeyPress(.downArrow) { highlighted = min(highlighted + 1, max(items.count - 1, 0)); return .handled }
                        .onKeyPress(.upArrow) { highlighted = max(highlighted - 1, 0); return .handled }
                        .onKeyPress(.escape) { close(); return .handled }
                        .accessibilityValue(items.indices.contains(highlighted) ? items[highlighted].title : "")
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 14)

                if !items.isEmpty {
                    Divider()
                    ScrollViewReader { proxy in
                        ScrollView {
                            LazyVStack(spacing: 2) {
                                ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                                    PaletteRow(item: item, highlighted: index == highlighted)
                                        .id(index)
                                        .onTapGesture { highlighted = index; run(items) }
                                        .accessibilityAddTraits(index == highlighted ? [.isButton, .isSelected] : .isButton)
                                        .accessibilityAction { highlighted = index; run(items) }
                                }
                            }
                            .padding(6)
                        }
                        .frame(maxHeight: 360)
                        .fixedSize(horizontal: false, vertical: true)
                        .onChange(of: highlighted) { _, index in proxy.scrollTo(index) }
                    }
                } else if !query.isEmpty {
                    Divider()
                    Text("No results")
                        .foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity)
                        .padding(18)
                }
                Divider()
                HStack(spacing: 14) {
                    KeyHint(keys: "↑↓", label: String(localized: "Move"))
                    KeyHint(keys: "↩", label: String(localized: "Choose"))
                    KeyHint(keys: "esc", label: String(localized: "Close"))
                    Spacer()
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .accessibilityHidden(true)
            }
            .frame(width: 580)
            // A floating panel over the content: Liquid Glass, as Spotlight.
            .glassEffect(.regular, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
            .shadow(color: .black.opacity(0.18), radius: 24, y: 10)
            .padding(.top, 64)
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Command Palette")
            .accessibilityAddTraits(.isModal)
        }
        .onChange(of: query) { highlighted = 0 }
        .onAppear { focused = true }
        .task { await model.selectedRepo?.loadBranches() }
    }

    private func run(_ items: [PaletteItem]) {
        guard items.indices.contains(highlighted) else { return }
        let item = items[highlighted]
        close()
        item.perform()
    }

    private func close() {
        model.isPalettePresented = false
    }

    private var allItems: [PaletteItem] {
        var items: [PaletteItem] = []
        if let repo = model.selectedRepo {
            items += actions(for: repo)
        }
        for group in model.groups where !group.name.isEmpty {
            items.append(PaletteItem(id: "group:\(group.name)", title: String(localized: "All of \(group.name)"),
                                     subtitle: String(localized: "Group · \(group.repos.count) repositories"),
                                     icon: "square.stack.3d.up") { model.selection = .group(group.name) })
        }
        for repo in model.repos {
            items.append(PaletteItem(id: "repo:\(repo.url.path)", title: repo.name,
                                     subtitle: [repo.group, repo.currentBranch].compactMap { $0 }.joined(separator: " · "),
                                     icon: "folder") { model.selection = .repo(repo.url) })
        }
        if let repo = model.selectedRepo, repo.operation == nil {
            let (locals, remotes) = visibleBranches(repo.branches, query: "")
            for branch in locals + remotes where !branch.isCurrent {
                items.append(PaletteItem(id: "branch:\(branch.ref)", title: String(localized: "Switch to \(branch.name)"),
                                         subtitle: String(localized: "Branch"),
                                         icon: branch.isRemote ? "cloud" : "arrow.triangle.branch") {
                    Task { await repo.checkout(branch) }
                })
            }
        }
        items.append(PaletteItem(id: "fetch-all", title: String(localized: "Fetch All Repositories"),
                                 icon: "arrow.trianglehead.2.clockwise") {
            Task { await model.fetchAll(quiet: false) }
        })
        items.append(PaletteItem(id: "rescan", title: String(localized: "Look for Repositories Again"), icon: "arrow.clockwise") {
            Task { await model.scanRepos() }
        })
        return items
    }

    private func actions(for repo: RepoModel) -> [PaletteItem] {
        let settings = model.settings
        var items: [PaletteItem] = []
        if repo.canPull {
            items.append(PaletteItem(id: "pull", title: String(localized: "Pull"), subtitle: repo.name, icon: "arrow.down") {
                Task { await repo.pull() }
            })
        }
        if repo.canPush {
            items.append(PaletteItem(id: "push",
                                     title: repo.pushPublishes ? String(localized: "Publish Branch") : String(localized: "Push"),
                                     subtitle: repo.name, icon: "arrow.up") { Task { await repo.push() } })
        }
        items += [
            PaletteItem(id: "fetch", title: String(localized: "Fetch"), subtitle: repo.name, icon: "arrow.trianglehead.2.clockwise") {
                Task { await repo.fetch() }
            },
            PaletteItem(id: "branch", title: String(localized: "Switch Branch…"), subtitle: repo.name, icon: "arrow.triangle.branch") {
                model.isBranchPickerPresented = true
            },
        ]
        if repo.operation == nil {
            items.append(PaletteItem(id: "merge", title: String(localized: "Merge Branch…"), subtitle: repo.name,
                                     icon: "arrow.triangle.merge") { model.isMergeSheetPresented = true })
        }
        if repo.canStageAll {
            items.append(PaletteItem(id: "stage-all", title: String(localized: "Stage All"), subtitle: repo.name,
                                     icon: "plus.circle") { Task { await repo.stageAll() } })
        }
        items += [
            PaletteItem(id: "editor", title: String(localized: "Open in \(Openers.appName(Openers.editorURL(settings: settings)))"),
                        subtitle: repo.name, icon: "chevron.left.forwardslash.chevron.right") {
                Openers.openInEditor(repo.url, settings: settings)
            },
            PaletteItem(id: "terminal", title: String(localized: "Open in \(Openers.appName(Openers.terminalURL(settings: settings)))"),
                        subtitle: repo.name, icon: "terminal") {
                Openers.openInTerminal(repo.url, settings: settings)
            },
            PaletteItem(id: "finder", title: String(localized: "Show in Finder"), subtitle: repo.name, icon: "folder") {
                Openers.revealInFinder(repo.url)
            },
            PaletteItem(id: "web", title: repo.remoteWeb?.openTitle ?? String(localized: "Open in Browser"),
                        subtitle: repo.name, icon: "safari") {
                Task { await Openers.openOnWeb(repo, app: model) }
            },
        ]
        if let branch = repo.currentBranch, repo.canCreatePullRequest, let url = repo.pullRequestURL(for: branch) {
            items.append(PaletteItem(id: "pr", title: String(localized: "Create Pull Request"), subtitle: branch,
                                     icon: "arrow.triangle.pull") { Openers.open(url) })
        }
        return items
    }
}

private struct PaletteRow: View {
    let item: PaletteItem
    let highlighted: Bool

    private var selectedText: Color { Color(nsColor: .alternateSelectedControlTextColor) }

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: item.icon)
                .font(.callout.weight(.medium))
                .frame(width: 26, height: 26)
                .foregroundStyle(highlighted ? selectedText : .secondary)
                .background(highlighted ? AnyShapeStyle(.white.opacity(0.2)) : AnyShapeStyle(.quaternary.opacity(0.7)),
                            in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                .accessibilityHidden(true)
            Text(item.title).lineLimit(1)
            Spacer(minLength: 8)
            Text(item.subtitle)
                .font(.callout)
                .lineLimit(1)
                .foregroundStyle(highlighted ? selectedText.opacity(0.85) : .secondary)
        }
        .foregroundStyle(highlighted ? selectedText : .primary)
        .padding(.horizontal, 8)
        .padding(.vertical, 5)
        .background(highlighted ? Color(nsColor: .selectedContentBackgroundColor) : .clear,
                    in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

/// "↩ Open" at the bottom of the palette.
private struct KeyHint: View {
    let keys: String
    let label: String

    var body: some View {
        HStack(spacing: 5) {
            Text(verbatim: keys)
                .font(.caption.weight(.semibold))
                .padding(.horizontal, 5)
                .padding(.vertical, 1)
                .background(.quaternary, in: RoundedRectangle(cornerRadius: 4, style: .continuous))
            Text(label).font(.caption)
        }
        .foregroundStyle(.secondary)
    }
}
