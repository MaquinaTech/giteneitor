import Foundation
@testable import GiteneitorCore

/// Git as the tests run it: the developer's global and system configuration (hooks paths, `push.default`,
/// `pull.rebase`, signing, templates…) is ignored, so results do not depend on the machine.
enum TestGit {
    static let environment: [String: String] = {
        var environment = ProcessInfo.processInfo.environment
        environment["GIT_CONFIG_GLOBAL"] = "/dev/null"
        environment["GIT_CONFIG_NOSYSTEM"] = "1"
        return environment
    }()

    static let runner = GitRunner(environment: environment)

    /// A new empty temporary folder, with symbolic links resolved (FSEvents reports real paths).
    static func temporaryFolder(_ label: String = "giteneitor") throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appending(path: "\(label)-\(UUID().uuidString)")
            .resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url.resolvingSymlinksInPath()
    }

    /// Initialises a repository with an identity and no signing.
    @discardableResult
    static func initRepository(at url: URL, branch: String = "main") async throws -> Repository {
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        try await runner.run(["init", "-q", "-b", branch], in: url)
        for (key, value) in [("user.name", "Test"), ("user.email", "test@example.com"), ("commit.gpgsign", "false")] {
            try await runner.run(["config", key, value], in: url)
        }
        return Repository(url: url, runner: runner)
    }

    static func write(_ text: String, to path: String, in repo: Repository) throws {
        let url = repo.url.appending(path: path)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try text.write(to: url, atomically: true, encoding: .utf8)
    }

    static func read(_ path: String, in repo: Repository) throws -> String {
        try String(contentsOf: repo.url.appending(path: path), encoding: .utf8)
    }

    static func exists(_ path: String, in repo: Repository) -> Bool {
        FileManager.default.fileExists(atPath: repo.url.appending(path: path).path)
    }

    /// Writes an executable script.
    static func script(_ body: String, at url: URL) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try ("#!/bin/sh\n" + body + "\n").write(to: url, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
    }

    /// Runs a shell command (outside git) and returns its trimmed stdout.
    @discardableResult
    static func shell(_ command: String, in directory: URL = FileManager.default.temporaryDirectory) async throws -> String {
        let output = try await ChildProcess(
            executable: URL(fileURLWithPath: "/bin/sh"), arguments: ["-c", command],
            directory: directory, environment: environment, input: nil
        ).run()
        return String(decoding: output.stdout, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Whether a process whose command line contains `marker` is running.
    static func isRunning(_ marker: String) async throws -> Bool {
        try await !shell("pgrep -f '\(marker)' || true").isEmpty
    }
}

/// Seconds elapsed while running `body`.
func measure(_ body: () async throws -> Void) async rethrows -> Double {
    let start = ContinuousClock.now
    try await body()
    let elapsed = ContinuousClock.now - start
    return Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18
}
