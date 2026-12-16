import Foundation
import Synchronization

/// Decides the `core.fsmonitor` value passed to every command a `Repository` runs.
///
/// git's builtin file-system monitor is kept when the user's configuration enables it as a boolean: it makes
/// `git status` fast in big repositories. Any other value, notably a hook *command*, is replaced by `false`:
/// the app runs `git status` on its own whenever files change, and a repository's `.git/config` (for example
/// one extracted from a downloaded archive) must never get a command executed that way.
///
/// The value is passed explicitly with `-c`, which overrides every configuration file, so a stale cache entry
/// can only cost speed, never run a command.
final class FSMonitorPolicy: Sendable {
    static let shared = FSMonitorPolicy()

    /// How long a lookup is trusted when the configuration files did not change (they may `include` others).
    static let lifetime: Duration = .seconds(600)

    private struct Entry: Sendable {
        let enabled: Bool
        let signature: [Date?]
        let checked: ContinuousClock.Instant
    }

    private let entries = Mutex<[URL: Entry]>([:])

    func options(for repository: Repository) async -> [String] {
        ["-c", "core.fsmonitor=\(await isBuiltinEnabled(for: repository))"]
    }

    func isBuiltinEnabled(for repository: Repository) async -> Bool {
        let signature = configSignature(for: repository)
        let now = ContinuousClock.now
        if let entry = entries.withLock({ $0[repository.url] }), entry.signature == signature,
           now - entry.checked < Self.lifetime {
            return entry.enabled
        }
        // `git config` itself never runs the monitor.
        let output = try? await repository.runner.run(
            ["config", "--type=bool", "--get", "core.fsmonitor"], in: repository.url, allowFailure: true
        )
        let enabled = output?.exitCode == 0 && output?.text.trimmingCharacters(in: .whitespacesAndNewlines) == "true"
        entries.withLock { $0[repository.url] = Entry(enabled: enabled, signature: signature, checked: now) }
        return enabled
    }

    /// Modification dates of the configuration files that usually hold `core.fsmonitor`.
    private func configSignature(for repository: Repository) -> [Date?] {
        let environment = repository.runner.environment
        let home = environment["HOME"] ?? NSHomeDirectory()
        var files = [
            environment["GIT_CONFIG_GLOBAL"] ?? home + "/.gitconfig",
            (environment["XDG_CONFIG_HOME"] ?? home + "/.config") + "/git/config",
        ]
        if let common = repository.localCommonGitDirectory() { files.append(common.appending(path: "config").path) }
        return files.map { (try? FileManager.default.attributesOfItem(atPath: $0)[.modificationDate]) as? Date }
    }
}
