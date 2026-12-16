import Foundation
import GiteneitorCore

/// What the app last saw before quitting: discovered repositories, their state and the shell environment.
///
/// It lets the window be drawn complete at once and refreshed afterwards in the background.
/// It is only a cache: if it is missing or damaged the app starts as on its first launch.
nonisolated struct AppCache: Codable, Sendable {
    struct Repo: Codable, Sendable {
        let path: String
        let group: String?
        var status: RepoStatus?
        var operation: Repository.Operation?
    }

    var roots: [String] = []
    var hidden: [String] = []
    var repos: [Repo] = []
    /// The part of the login shell's environment that is safe to store (`ShellEnvironment.persistable`).
    var environment: [String: String]?

    /// Larger statuses (a huge untracked tree) are not cached: they would make the file big and slow to read.
    static let maxCachedChanges = 1_000

    static var fileURL: URL {
        URL.cachesDirectory.appending(path: "Giteneitor/state.json")
    }

    static func load() -> AppCache? {
        guard let data = try? Data(contentsOf: fileURL),
              var cache = try? JSONDecoder().decode(AppCache.self, from: data)
        else { return nil }
        // Only the persistable part is ever used, whatever the file holds.
        cache.environment = cache.environment.map(ShellEnvironment.persistable)
        return cache
    }

    func save() {
        guard let data = try? JSONEncoder().encode(self) else { return }
        let url = Self.fileURL
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? data.write(to: url, options: .atomic)
    }
}
