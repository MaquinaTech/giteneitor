import AppKit
import SwiftUI

enum SettingsTab: String {
    case general, branches, apps
}

struct SettingsView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        TabView(selection: $model.settingsTab) {
            Tab("General", systemImage: "gearshape", value: .general) { GeneralSettings() }
            Tab("Branches", systemImage: "arrow.triangle.branch", value: .branches) { BranchSettings() }
            Tab("Apps", systemImage: "app.badge", value: SettingsTab.apps) { AppsSettings() }
        }
        .frame(width: 540)
    }
}

private struct GeneralSettings: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        Form {
            Section {
                ForEach(model.settings.rootFolders, id: \.self) { folder in
                    HStack {
                        Image(systemName: "folder").accessibilityHidden(true)
                        Text((folder as NSString).abbreviatingWithTildeInPath)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        Spacer()
                        Button {
                            model.settings.rootFolders.removeAll { $0 == folder }
                        } label: {
                            Image(systemName: "minus.circle")
                        }
                        .buttonStyle(.borderless)
                        .help("Remove folder")
                        .accessibilityLabel(String(localized: "Remove \((folder as NSString).abbreviatingWithTildeInPath)"))
                    }
                }
                Button("Add Folder…") { addFolder() }
            } header: {
                Text("Folders with Repositories")
            } footer: {
                Text("Repositories are found up to 3 levels deep. Each subfolder is shown as a group.")
                    .foregroundStyle(.secondary)
            }

            if !model.settings.hiddenRepos.isEmpty {
                Section("Hidden Repositories") {
                    ForEach(model.settings.hiddenRepos, id: \.self) { path in
                        HStack {
                            Text((path as NSString).abbreviatingWithTildeInPath)
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer()
                            Button("Show") {
                                model.settings.hiddenRepos.removeAll { $0 == path }
                                Task { await model.scanRepos() }
                            }
                        }
                    }
                }
            }

            Section {
                Picker("Automatic fetch", selection: $model.settings.autoFetchMinutes) {
                    Text("Off").tag(0)
                    Text("Every 5 minutes").tag(5)
                    Text("Every 15 minutes").tag(15)
                    Text("Every 30 minutes").tag(30)
                }
                Toggle("Show in the menu bar", isOn: $model.settings.showMenuBarExtra)
            } footer: {
                Text("Automatic fetch only runs while the app is in front. With the menu bar icon, closing the window keeps the app running.")
                    .foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .frame(height: 440)
    }

    private func addFolder() {
        model.chooseRootFolder()
    }
}

private struct BranchSettings: View {
    @Environment(AppModel.self) private var model
    @ViewLocalState private var protectedText = ""

    var body: some View {
        @Bindable var model = model
        Form {
            Section {
                TextField("Protected branches", text: $protectedText, prompt: Text(verbatim: "main, master, release/*"))
                    .onSubmit(save)
                    .onChange(of: protectedText) { save() }
            } footer: {
                Text("Comma-separated; * matches any text (release/*). They show a lock, and pushing to them asks for confirmation. The real protection is enforced by your git server.")
                    .foregroundStyle(.secondary)
            }
            Section {
                TextField("Default merge source", text: $model.settings.mergeSourceBranch,
                          prompt: Text("Remote's default branch"))
                Toggle("Fetch before merging", isOn: $model.settings.fetchBeforeMerge)
            } footer: {
                Text("Branch preselected in “Merge Branch…” and offered as the base for new branches. Leave it empty to use the remote's default branch (origin/HEAD).")
                    .foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .frame(height: 320)
        .onAppear { protectedText = model.settings.protectedBranches.joined(separator: ", ") }
    }

    private func save() {
        let names = protectedText.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        if names != model.settings.protectedBranches { model.settings.protectedBranches = names }
    }
}

private struct AppsSettings: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        Form {
            LabeledContent("Editor") {
                appPicker(current: Openers.editorURL(settings: model.settings),
                          isCustom: model.settings.editorAppPath != nil) { model.settings.editorAppPath = $0 }
            }
            LabeledContent("Terminal") {
                appPicker(current: Openers.terminalURL(settings: model.settings),
                          isCustom: model.settings.terminalAppPath != nil) { model.settings.terminalAppPath = $0 }
            }
        }
        .formStyle(.grouped)
        .frame(height: 170)
    }

    private func appPicker(current: URL?, isCustom: Bool, set: @escaping (String?) -> Void) -> some View {
        HStack {
            if let current {
                Image(nsImage: NSWorkspace.shared.icon(forFile: current.path))
                    .resizable()
                    .frame(width: 18, height: 18)
                    .accessibilityHidden(true)
            }
            Text(Openers.appName(current))
            Button("Change…") {
                let panel = NSOpenPanel()
                panel.allowedContentTypes = [.application]
                panel.directoryURL = URL(fileURLWithPath: "/Applications")
                if panel.runModal() == .OK, let url = panel.url { set(url.path) }
            }
            if isCustom {
                Button("Use Default") { set(nil) }
            }
        }
    }
}
