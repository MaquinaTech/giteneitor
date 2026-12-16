import Foundation

/// The environment of the user's login shell.
///
/// Apps opened from the Dock get a minimal `PATH` (`/usr/bin:/bin…`). Git hooks such as husky need `node`
/// (nvm, Homebrew…), so the shell's real environment is read once at launch, like VS Code does.
public enum ShellEnvironment {
    private static let startMarker = "__GITENEITOR_ENV_START__"
    private static let endMarker = "__GITENEITOR_ENV_END__"

    /// Runs the shell as an interactive login shell (`$SHELL -ilc`, see `arguments(forShell:)`) and returns its
    /// environment, or `fallback(_:)` if that fails or takes longer than `timeout`. Background jobs started by the
    /// shell's startup files cannot delay it: the shell runs in its own process group, which is stopped on timeout,
    /// and lingering pipes are abandoned.
    public static func load(
        shell: String = ProcessInfo.processInfo.environment["SHELL"] ?? "/bin/zsh",
        timeout: Duration = .seconds(8)
    ) async -> [String: String] {
        let base = ProcessInfo.processInfo.environment
        let process = ChildProcess(
            executable: URL(fileURLWithPath: shell),
            arguments: arguments(forShell: shell),
            directory: FileManager.default.homeDirectoryForCurrentUser,
            environment: base,
            input: nil
        )
        // The exit code is not checked: a startup file may fail after `env` has run.
        guard let output = try? await process.run(timeout: timeout),
              let parsed = parse(output.stdout), parsed["PATH"] != nil
        else {
            return fallback(base)
        }
        return parsed
    }

    /// Prints the environment between markers, which isolate it from whatever the startup files print. Valid in
    /// sh, bash, zsh, ksh, fish, csh and tcsh: no quotes, and `env` by its path so no alias or function replaces it.
    static let script = "printf \(startMarker); /usr/bin/env -0; printf \(endMarker)"

    /// Arguments for an interactive login shell that runs `script`. csh and tcsh only accept `-l` alone, so they
    /// run as interactive shells (which read `.cshrc`/`.tcshrc`); nushell gets the script through `/bin/sh`.
    static func arguments(forShell shell: String) -> [String] {
        switch URL(fileURLWithPath: shell).lastPathComponent {
        case "csh", "tcsh": ["-ic", script]
        case "nu": ["-l", "-i", "-c", "^/bin/sh -c '\(script)'"]
        default: ["-ilc", script]
        }
    }

    static func parse(_ data: Data) -> [String: String]? {
        let text = String(decoding: data, as: UTF8.self)
        guard let start = text.range(of: startMarker),
              let end = text.range(of: endMarker, range: start.upperBound..<text.endIndex)
        else { return nil }

        var environment: [String: String] = [:]
        for entry in text[start.upperBound..<end.lowerBound].split(separator: "\0") {
            guard let equals = entry.firstIndex(of: "=") else { continue }
            environment[String(entry[..<equals])] = String(entry[entry.index(after: equals)...])
        }
        return environment.isEmpty ? nil : environment
    }

    /// Folders where package managers put their tools: Homebrew, MacPorts and Nix.
    static let commonToolFolders = [
        "/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin", "~/.nix-profile/bin",
        "/nix/var/nix/profiles/default/bin", "/run/current-system/sw/bin",
    ]

    /// If the shell fails, at least the usual package managers' folders that exist are added to `PATH`.
    static func fallback(
        _ base: [String: String],
        home: String = FileManager.default.homeDirectoryForCurrentUser.path,
        exists: (String) -> Bool = { FileManager.default.fileExists(atPath: $0) }
    ) -> [String: String] {
        var environment = base
        let extra = commonToolFolders.map { $0.hasPrefix("~/") ? home + $0.dropFirst() : $0 }.filter(exists)
        let current = (base["PATH"] ?? "/usr/bin:/bin:/usr/sbin:/sbin").split(separator: ":").map(String.init)
        environment["PATH"] = (extra.filter { !current.contains($0) } + current).joined(separator: ":")
        return environment
    }

    /// The part of `environment` that is safe to store on disk to start faster next time: `PATH`, locale and
    /// toolchain locations (`NVM_DIR`, `JAVA_HOME`, `PYENV_ROOT`…). Never anything that looks like a secret
    /// (`*TOKEN*`, `*SECRET*`, `*KEY*`, `*PASSWORD*`…) and never session-specific values.
    public static func persistable(_ environment: [String: String]) -> [String: String] {
        environment.filter { isPersistable($0.key) }
    }

    static let persistableNames: Set<String> = [
        "PATH", "MANPATH", "INFOPATH", "LANG", "SHELL", "EDITOR", "VISUAL",
        "HOMEBREW_PREFIX", "HOMEBREW_CELLAR", "HOMEBREW_REPOSITORY",
        "NVM_BIN", "NVM_INC", "PNPM_HOME", "BUN_INSTALL", "DENO_INSTALL", "VOLTA_HOME", "FNM_DIR",
        "GOPATH", "GOROOT", "CARGO_HOME", "RUSTUP_HOME", "JAVA_HOME", "ANDROID_HOME", "ANDROID_SDK_ROOT",
        "PYENV_ROOT", "RBENV_ROOT", "ASDF_DIR", "ASDF_DATA_DIR", "MISE_DATA_DIR", "SDKMAN_DIR",
        "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "GNUPGHOME",
    ]

    private static let secretMarkers = ["TOKEN", "SECRET", "KEY", "PASS", "AUTH", "CREDENTIAL", "COOKIE", "SESSION", "PRIVATE"]

    static func isPersistable(_ name: String) -> Bool {
        let upper = name.uppercased()
        if secretMarkers.contains(where: upper.contains) { return false }
        if persistableNames.contains(name) || name.hasPrefix("LC_") { return true }
        return ["_HOME", "_ROOT", "_DIR"].contains(where: name.hasSuffix) && !name.hasPrefix("TMUX")
    }
}
