import Foundation

/// Real host names of SSH host aliases (`Host github-work` with `HostName github.com` in `~/.ssh/config`).
///
/// Asks `ssh -G <alias>`, which only evaluates the configuration and never connects. Each alias is resolved once
/// per launch; when `ssh` fails or takes too long the alias is kept as the host name.
public actor SSHHostResolver {
    public static let shared = SSHHostResolver()

    private var cache: [String: String?] = [:]
    private let executable: URL
    private let timeout: Duration

    init(executable: URL = URL(fileURLWithPath: "/usr/bin/ssh"), timeout: Duration = .seconds(2)) {
        self.executable = executable
        self.timeout = timeout
    }

    /// The `hostname` that `ssh` would connect to for `alias`, or `nil` if it cannot be read.
    public func hostName(for alias: String, environment: [String: String]) async -> String? {
        if let cached = cache[alias] { return cached }
        let resolved = await resolve(alias, environment: environment)
        cache[alias] = resolved
        return resolved
    }

    private func resolve(_ alias: String, environment: [String: String]) async -> String? {
        // A host name never starts with `-` and has no spaces: anything else could read as an option.
        guard Self.isPlainHost(alias) else { return nil }
        let process = ChildProcess(
            executable: executable, arguments: ["-G", "--", alias],
            directory: FileManager.default.homeDirectoryForCurrentUser, environment: environment, input: nil
        )
        guard let output = try? await process.run(timeout: timeout), output.exitCode == 0 else { return nil }
        return Self.hostName(fromConfig: String(decoding: output.stdout, as: UTF8.self))
    }

    static func isPlainHost(_ host: String) -> Bool {
        !host.isEmpty && !host.hasPrefix("-")
            && host.unicodeScalars.allSatisfy { CharacterSet.alphanumerics.contains($0) || "._-".unicodeScalars.contains($0) }
    }

    /// The value of the `hostname` line of `ssh -G` output.
    static func hostName(fromConfig output: String) -> String? {
        for line in output.split(whereSeparator: \.isNewline) {
            let parts = line.split(separator: " ", maxSplits: 1)
            if parts.count == 2, parts[0].lowercased() == "hostname" {
                let value = parts[1].trimmingCharacters(in: .whitespaces)
                return value.isEmpty ? nil : value
            }
        }
        return nil
    }
}
