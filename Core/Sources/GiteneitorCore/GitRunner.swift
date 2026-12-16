import Foundation

/// Raw result of a git command.
public struct GitOutput: Sendable {
    public let exitCode: Int32
    public let stdout: Data
    public let stderr: String
    /// `stdout` was cut at the requested `maxOutputBytes` and git was stopped.
    public let truncated: Bool

    public var text: String { String(decoding: stdout, as: UTF8.self) }
}

/// Runs `git` as a subprocess (see `executable(searching:)` for which one).
///
/// Uses the user's environment (SSH keys, `~/.gitconfig`, `PATH` for hooks such as husky) and forces
/// a non-interactive mode so no command ever waits for a password.
public struct GitRunner: Sendable {
    public var executable: URL
    public var environment: [String: String]

    public init(
        executable: URL = GitRunner.defaultExecutable,
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) {
        self.executable = executable
        self.environment = environment
    }

    /// Runs `git <arguments>` in `directory`.
    ///
    /// Throws `GitError` if the exit code is not 0, unless `allowFailure` is `true`.
    /// The process (and everything it started) is stopped when the task is cancelled, after `timeout`
    /// in total, or after `idleTimeout` without any output. With `maxOutputBytes`, reading stops at that
    /// size, git is stopped and the output is marked `truncated` (never an error).
    @discardableResult
    public func run(
        _ arguments: [String],
        in directory: URL,
        input: Data? = nil,
        allowFailure: Bool = false,
        timeout: Duration? = nil,
        idleTimeout: Duration? = nil,
        maxOutputBytes: Int? = nil
    ) async throws -> GitOutput {
        try await run(
            arguments, options: [], in: directory, input: input, allowFailure: allowFailure,
            timeout: timeout, idleTimeout: idleTimeout, maxOutputBytes: maxOutputBytes
        )
    }

    /// `options` are global git options (`-c key=value`, `--literal-pathspecs`) placed before the command.
    /// They are left out of `GitError.arguments`, so messages name the command itself.
    func run(
        _ arguments: [String],
        options: [String],
        in directory: URL,
        input: Data? = nil,
        allowFailure: Bool = false,
        timeout: Duration? = nil,
        idleTimeout: Duration? = nil,
        maxOutputBytes: Int? = nil
    ) async throws -> GitOutput {
        let process = ChildProcess(
            executable: executable,
            arguments: Self.baseArguments + options + arguments,
            directory: directory,
            environment: Self.childEnvironment(from: environment),
            input: input
        )
        let raw: ChildProcess.Output
        do {
            raw = try await process.run(limits: .init(
                timeout: timeout, idleTimeout: idleTimeout, maxOutputBytes: maxOutputBytes
            ))
        } catch ChildProcess.Failure.timedOut {
            // Which limit fired: the idle one unless a shorter total limit was also set.
            let idle = idleTimeout.flatMap { idle in timeout.map { idle < $0 ? idle : nil } ?? idle }
            throw GitError.timedOut(arguments: arguments, silence: idle)
        } catch ChildProcess.Failure.launch(let message) {
            throw GitError(arguments: arguments, exitCode: -1, stderr: message)
        }
        let output = GitOutput(
            exitCode: raw.exitCode,
            stdout: raw.stdout,
            stderr: String(decoding: raw.stderr, as: UTF8.self),
            truncated: raw.truncated
        )
        if output.exitCode != 0 && !allowFailure && !output.truncated {
            // Some errors (e.g. "nothing to commit") are printed on stdout.
            let message = [output.stderr, output.text].filter { !$0.isEmpty }.joined(separator: "\n")
            throw GitError(arguments: arguments, exitCode: output.exitCode, stderr: message)
        }
        return output
    }

    /// The `git` the user gets in a terminal: the first executable `git` on `path` (the login shell's `PATH`, so
    /// Homebrew, MacPorts or Nix installs win). Apple's `/usr/bin/git` shim, or no `git` on `path`, mean
    /// `defaultExecutable`.
    public static func executable(searching path: String?) -> URL {
        let fileManager = FileManager.default
        for folder in (path ?? "").split(separator: ":") where folder.hasPrefix("/") {
            let candidate = URL(fileURLWithPath: String(folder)).appending(path: "git")
            var isDirectory: ObjCBool = false
            guard fileManager.fileExists(atPath: candidate.path, isDirectory: &isDirectory), !isDirectory.boolValue,
                  fileManager.isExecutableFile(atPath: candidate.path)
            else { continue }
            return candidate.standardizedFileURL.path == "/usr/bin/git" ? defaultExecutable : candidate
        }
        return defaultExecutable
    }

    /// The real `git` from the Command Line Tools or Xcode.
    ///
    /// `/usr/bin/git` is a shim that runs `xcrun` to find it: one extra process per call.
    public static let defaultExecutable: URL = {
        let fileManager = FileManager.default
        var developerDirs: [String] = []
        if let dir = ProcessInfo.processInfo.environment["DEVELOPER_DIR"] { developerDirs.append(dir) }
        // Whatever `xcode-select` chose.
        if let dir = try? fileManager.destinationOfSymbolicLink(atPath: "/var/db/xcode_select_link") {
            developerDirs.append(dir)
        }
        developerDirs.append("/Library/Developer/CommandLineTools")
        for dir in developerDirs {
            let candidate = URL(fileURLWithPath: dir).appending(path: "usr/bin/git")
            if fileManager.isExecutableFile(atPath: candidate.path) { return candidate }
        }
        return URL(fileURLWithPath: "/usr/bin/git")
    }()

    /// Common options: unescaped paths, no colour, no pager.
    static let baseArguments = ["-c", "core.quotePath=false", "-c", "color.ui=false", "--no-pager"]

    static let overrides = [
        "GIT_TERMINAL_PROMPT": "0",
        "GIT_OPTIONAL_LOCKS": "0",
        "GIT_EDITOR": "true",
        "GIT_SEQUENCE_EDITOR": "true",
        "GIT_MERGE_AUTOEDIT": "no",
        "SSH_ASKPASS_REQUIRE": "never",
        // English messages for `GitError.classify`, without forcing the C locale on hooks.
        "LC_MESSAGES": "C",
    ]

    /// Variables that would point git at another repository, index or pathspec mode. They are set,
    /// for example, when the app or the tests are started from inside a git hook.
    static let scrubbedVariables: Set<String> = [
        "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR", "GIT_NAMESPACE", "GIT_PREFIX", "GIT_INTERNAL_SUPER_PREFIX", "GIT_QUARANTINE_PATH",
        "GIT_CONFIG_PARAMETERS", "GIT_LITERAL_PATHSPECS", "GIT_GLOB_PATHSPECS", "GIT_NOGLOB_PATHSPECS",
        "GIT_ICASE_PATHSPECS", "GIT_PAGER", "LANGUAGE",
    ]

    /// The environment git runs with: the user's, minus repository overrides, plus `overrides`.
    static func childEnvironment(from base: [String: String]) -> [String: String] {
        var environment = base.filter { !scrubbedVariables.contains($0.key) }
        // `LC_ALL` would override `LC_MESSAGES`. Its character set is kept for hooks via `LC_CTYPE`.
        let all = environment.removeValue(forKey: "LC_ALL")
        if environment["LC_CTYPE"] == nil {
            if let all, !all.isEmpty {
                environment["LC_CTYPE"] = all
            } else if environment["LANG"] == nil {
                environment["LC_CTYPE"] = "UTF-8"
            }
        }
        environment.merge(overrides) { _, new in new }
        return environment
    }
}
