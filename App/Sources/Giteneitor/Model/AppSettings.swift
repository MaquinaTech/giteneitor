import Foundation
import GiteneitorCore

/// Persistent preferences. Every field has a default so that older files still load.
struct AppSettings: Codable, Equatable {
    /// Empty by default: the first launch fills it with `commonCodeFolders()` (see `SettingsStore.load()`).
    var rootFolders: [String] = []
    var favorites: [String] = []
    var hiddenRepos: [String] = []
    /// Exact names or shell-style patterns (`release/*`).
    var protectedBranches: [String] = ["main", "master"]
    /// Branch preselected in "Merge Branch…"; empty means the remote's default branch (`origin/HEAD`).
    var mergeSourceBranch = ""
    var fetchBeforeMerge = true
    /// 0 = off.
    var autoFetchMinutes = 0
    var showMenuBarExtra = false
    var editorAppPath: String?
    var terminalAppPath: String?
    var commitHistory: [String] = []
    /// Font size of the diff and the conflict editor (⌘+ / ⌘−).
    var codeFontSize: Double = AppSettings.defaultCodeFontSize

    static let defaultCodeFontSize: Double = 12
    static let codeFontSizes: ClosedRange<Double> = 9...24

    init() {}

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let defaults = AppSettings()
        func value<T: Decodable>(_ key: CodingKeys, _ fallback: T) -> T {
            (try? container.decodeIfPresent(T.self, forKey: key)) ?? fallback
        }
        rootFolders = value(.rootFolders, defaults.rootFolders)
        favorites = value(.favorites, defaults.favorites)
        hiddenRepos = value(.hiddenRepos, defaults.hiddenRepos)
        protectedBranches = value(.protectedBranches, defaults.protectedBranches)
        mergeSourceBranch = value(.mergeSourceBranch, defaults.mergeSourceBranch)
        fetchBeforeMerge = value(.fetchBeforeMerge, defaults.fetchBeforeMerge)
        autoFetchMinutes = value(.autoFetchMinutes, defaults.autoFetchMinutes)
        showMenuBarExtra = value(.showMenuBarExtra, defaults.showMenuBarExtra)
        editorAppPath = value(.editorAppPath, defaults.editorAppPath)
        terminalAppPath = value(.terminalAppPath, defaults.terminalAppPath)
        commitHistory = value(.commitHistory, defaults.commitHistory)
        codeFontSize = min(max(value(.codeFontSize, defaults.codeFontSize), Self.codeFontSizes.lowerBound),
                           Self.codeFontSizes.upperBound)
    }

    var protected: BranchProtection { BranchProtection(patterns: protectedBranches) }

    /// First-launch guess at where repositories live: the usual code folders in the home folder that exist.
    /// Empty when there are none; the window then offers to choose a folder. Folders that macOS protects with a
    /// privacy prompt (Documents, Desktop, Downloads) are never probed.
    static func commonCodeFolders(home: URL = FileManager.default.homeDirectoryForCurrentUser) -> [String] {
        let names = ["Developer", "Projects", "Code", "Repos", "src", "dev", "Sites", "GitHub"]
        var seen = Set<String>()
        return names.compactMap { name -> String? in
            let url = home.appending(path: name, directoryHint: .isDirectory)
            var isDirectory: ObjCBool = false
            guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isDirectory), isDirectory.boolValue
            else { return nil }
            // The same folder under two names (a symbolic link, or `dev` and `Dev` on a case-insensitive volume)
            // is listed once.
            let real = url.resolvingSymlinksInPath().standardizedFileURL
            let canonical = (try? real.resourceValues(forKeys: [.canonicalPathKey]).canonicalPath) ?? real.path
            guard seen.insert(canonical).inserted else { return nil }
            return url.path
        }
    }

    mutating func remember(commitMessage: String) {
        let trimmed = commitMessage.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        commitHistory.removeAll { $0 == trimmed }
        commitHistory.insert(trimmed, at: 0)
        commitHistory = Array(commitHistory.prefix(30))
    }
}

/// Branches that are not pushed to directly: exact names or shell-style patterns (`release/*`).
/// Only used to flag them in the UI; the real protection is enforced by the server.
struct BranchProtection: Equatable {
    let patterns: [String]

    func contains(_ name: String) -> Bool {
        patterns.contains { pattern in
            pattern.contains(where: { "*?[".contains($0) }) ? fnmatch(pattern, name, 0) == 0 : pattern == name
        }
    }

    func contains(_ branch: Branch) -> Bool {
        contains(branch.localName)
    }
}

enum SettingsStore {
    static var fileURL: URL {
        URL.applicationSupportDirectory.appending(path: "Giteneitor/settings.json")
    }

    /// The saved preferences, or the defaults. On the first launch (no file yet) the usual code folders that exist
    /// become the root folders, and that choice is saved. A file that cannot be read as preferences is kept aside
    /// (`settings.json.unreadable`) instead of being overwritten by the next save.
    static func load() -> AppSettings {
        guard FileManager.default.fileExists(atPath: fileURL.path) else {
            var settings = AppSettings()
            settings.rootFolders = AppSettings.commonCodeFolders()
            save(settings)
            return settings
        }
        guard let data = try? Data(contentsOf: fileURL) else { return AppSettings() }
        if let settings = try? JSONDecoder().decode(AppSettings.self, from: data) { return settings }
        let backup = fileURL.appendingPathExtension("unreadable")
        try? FileManager.default.removeItem(at: backup)
        try? FileManager.default.moveItem(at: fileURL, to: backup)
        return AppSettings()
    }

    static func save(_ settings: AppSettings) {
        let url = fileURL
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        guard let data = try? encoder.encode(settings) else { return }
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? data.write(to: url, options: .atomic)
    }
}
