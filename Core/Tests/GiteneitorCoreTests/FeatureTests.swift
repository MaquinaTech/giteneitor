import Foundation
import Testing
@testable import GiteneitorCore

@Suite struct FuzzyMatcherTests {
    @Test func matchesSubsequencesIgnoringCaseAndAccents() {
        #expect(FuzzyMatcher.score("pj898", in: "PROJ-898") != nil)
        #expect(FuzzyMatcher.score("indice", in: "PROJ-1048-índice-implement") != nil)
        #expect(FuzzyMatcher.score("xyz", in: "PROJ-898") == nil)
        #expect(FuzzyMatcher.score("", in: "anything") == 0)
    }

    @Test func ranksBetterMatchesFirst() {
        let items = ["feature/PROJ-1070-something", "devel", "origin/devel", "PROJ-898", "release"]
        #expect(FuzzyMatcher.filter(items, query: "dev", key: { $0 }).prefix(2) == ["devel", "origin/devel"])
        #expect(FuzzyMatcher.filter(items, query: "898", key: { $0 }) == ["PROJ-898"])
        #expect(FuzzyMatcher.filter(items, query: "  ", key: { $0 }) == items)
    }
}

@Suite struct ConflictParserTests {
    let text = """
    import a
    <<<<<<< HEAD
    const x = 1
    ||||||| base
    const x = 0
    =======
    const x = 2
    const y = 3
    >>>>>>> devel
    end

    """

    @Test func parsesBlocksWithBase() throws {
        let file = ConflictParser.parse(text)
        #expect(file.segments.count == 3)
        let block = try #require(file.blocks.first)
        #expect(block.ours == ["const x = 1"])
        #expect(block.base == ["const x = 0"])
        #expect(block.theirs == ["const x = 2", "const y = 3"])
        #expect(block.oursLabel == "HEAD" && block.theirsLabel == "devel")
    }

    @Test func resolvesWithChoices() {
        let file = ConflictParser.parse(text)
        #expect(file.resolved(with: [.ours]) == "import a\nconst x = 1\nend\n")
        #expect(file.resolved(with: [.theirs]) == "import a\nconst x = 2\nconst y = 3\nend\n")
        #expect(file.resolved(with: [.both]) == "import a\nconst x = 1\nconst x = 2\nconst y = 3\nend\n")
        // Without a choice, the text stays as it was.
        #expect(file.resolved(with: [nil]) == text)
    }

    @Test func keepsWindowsLineEndings() throws {
        let crlf = "a\r\n<<<<<<< HEAD\r\nmine\r\n=======\r\ntheirs\r\n>>>>>>> devel\r\nend\r\n"
        let file = ConflictParser.parse(crlf)
        #expect(file.blocks.first?.theirsLabel == "devel")
        #expect(file.resolved(with: [.theirs]) == "a\r\ntheirs\r\nend\r\n")
    }

    @Test func diffParserSplitsWindowsLines() {
        let output = "diff --git a/f b/f\nnew file mode 100644\n--- /dev/null\n+++ b/f\n@@ -0,0 +1,2 @@\n+one\r\n+two\r\n"
        let lines = DiffParser.parse(output).first?.hunks.first?.lines ?? []
        #expect(lines.map(\.text) == ["one", "two"])
    }

    @Test func fileWithoutConflictsIsUnchanged() {
        let plain = "a\nb"
        let file = ConflictParser.parse(plain)
        #expect(file.blocks.isEmpty)
        #expect(file.resolved(with: []) == plain)
    }

    /// A Markdown setext underline is content, not the `=======` separator.
    @Test func longerRunsAreContent() throws {
        let text = "<<<<<<< HEAD\nTitle\n==========\n=======\nOther\n>>>>>>> branch\n"
        let block = try #require(ConflictParser.parse(text).blocks.first)
        #expect(block.ours == ["Title", "=========="])
        #expect(block.theirs == ["Other"])
        #expect(ConflictParser.parse(text).resolved(with: [.ours]) == "Title\n==========\n")
    }

    /// A `<<<<<<<<<<` content line must not open a block that swallows the real one.
    @Test func longOpeningRunIsContent() throws {
        let text = "<<<<<<<<<< art\n<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x\n"
        let file = ConflictParser.parse(text)
        #expect(file.blocks.count == 1)
        #expect(file.resolved(with: [.theirs]) == "<<<<<<<<<< art\nb\n")
    }

    /// git writes longer inner markers into the base of a recursive merge.
    @Test func innerMarkersInBaseAreContent() throws {
        let text = """
        <<<<<<< HEAD
        ours
        ||||||| merged common ancestors
        <<<<<<<<< Temporary merge branch 1
        base 1
        =========
        base 2
        >>>>>>>>> Temporary merge branch 2
        =======
        theirs
        >>>>>>> other

        """
        let block = try #require(ConflictParser.parse(text).blocks.first)
        #expect(block.ours == ["ours"])
        #expect(block.base?.count == 5)
        #expect(block.theirs == ["theirs"])
        #expect(block.theirsLabel == "other")
    }

    @Test func markerRules() {
        #expect(ConflictParser.isMarker("=======", "=", size: 7, allowsLabel: false))
        #expect(ConflictParser.isMarker("=======\r", "=", size: 7, allowsLabel: false))
        #expect(!ConflictParser.isMarker("======= x", "=", size: 7, allowsLabel: false))
        #expect(ConflictParser.isMarker("<<<<<<< HEAD", "<", size: 7))
        #expect(!ConflictParser.isMarker("<<<<<<<HEAD", "<", size: 7))
        #expect(!ConflictParser.isMarker("<<<<<<<<", "<", size: 7))
        #expect(ConflictParser.parse("<<<<<<<<< a\nx\n=========\ny\n>>>>>>>>> b\n", markerSize: 9).blocks.count == 1)
    }
}

@Suite struct ShellEnvironmentTests {
    @Test func parsesBetweenMarkers() {
        let data = Data("prompt noise__GITENEITOR_ENV_START__PATH=/a:/b\0HOME=/Users/x\0VAR=with=equals\0__GITENEITOR_ENV_END__more".utf8)
        let env = ShellEnvironment.parse(data)
        #expect(env == ["PATH": "/a:/b", "HOME": "/Users/x", "VAR": "with=equals"])
        #expect(ShellEnvironment.parse(Data("no markers".utf8)) == nil)
    }

    @Test func fallbackAddsPackageManagersThatExist() {
        let existing: Set = ["/opt/homebrew/bin", "/opt/local/bin", "/home/x/.nix-profile/bin", "/usr/bin"]
        let env = ShellEnvironment.fallback(["PATH": "/usr/bin:/bin"], home: "/home/x", exists: existing.contains)
        #expect(env["PATH"] == "/opt/homebrew/bin:/opt/local/bin:/home/x/.nix-profile/bin:/usr/bin:/bin")
    }

    /// csh and tcsh reject `-ilc`; the script runs in every POSIX-like shell, fish and csh.
    @Test func shellArguments() async throws {
        #expect(ShellEnvironment.arguments(forShell: "/bin/zsh").first == "-ilc")
        #expect(ShellEnvironment.arguments(forShell: "/opt/homebrew/bin/fish").first == "-ilc")
        #expect(ShellEnvironment.arguments(forShell: "/bin/tcsh").first == "-ic")
        #expect(ShellEnvironment.arguments(forShell: "/usr/local/bin/nu").prefix(3) == ["-l", "-i", "-c"])
        #expect(!ShellEnvironment.script.contains("'"))
        for shell in ["/bin/zsh", "/bin/bash", "/bin/tcsh", "/bin/csh"] where FileManager.default.fileExists(atPath: shell) {
            let env = await ShellEnvironment.load(shell: shell)
            #expect(env["PATH"]?.isEmpty == false, "\(shell)")
            #expect(env["HOME"] != nil, "\(shell)")
        }
    }

    @Test func loadsRealShellPath() async {
        let env = await ShellEnvironment.load()
        #expect(env["PATH"]?.isEmpty == false)
    }

    /// A startup file that leaves a background job holding stdout must not delay the result.
    @Test func backgroundJobDoesNotDelayLoading() async throws {
        let folder = try TestGit.temporaryFolder("shell")
        let shell = folder.appending(path: "fake-shell")
        try TestGit.script("""
        sleep 7.4321 &
        printf '__GITENEITOR_ENV_START__PATH=/fake\\000__GITENEITOR_ENV_END__'
        """, at: shell)
        var env: [String: String] = [:]
        let elapsed = await measure { env = await ShellEnvironment.load(shell: shell.path) }
        #expect(env["PATH"] == "/fake")
        #expect(elapsed < 5)
        try await TestGit.shell("pkill -f 'sleep 7.4321' || true")
    }

    /// A shell that hangs is stopped at the timeout and the fallback is used.
    @Test func hangingShellTimesOut() async throws {
        let folder = try TestGit.temporaryFolder("shell")
        let shell = folder.appending(path: "hanging-shell")
        try TestGit.script("sleep 8.4321", at: shell)
        var env: [String: String] = [:]
        let elapsed = await measure { env = await ShellEnvironment.load(shell: shell.path, timeout: .milliseconds(300)) }
        #expect(elapsed < 5)
        #expect(env["PATH"]?.contains("/opt/homebrew/bin") == true)
        #expect(try await !TestGit.isRunning("sleep 8.4321"))
    }

    @Test func persistableKeepsToolchainsAndDropsSecrets() {
        let env = [
            "PATH": "/a", "LANG": "es_ES.UTF-8", "LC_CTYPE": "UTF-8", "NVM_DIR": "/n", "JAVA_HOME": "/j",
            "GITHUB_TOKEN": "x", "AWS_SECRET_ACCESS_KEY": "x", "NPM_TOKEN": "x", "OPENAI_API_KEY": "x",
            "DB_PASSWORD": "x", "TERM_SESSION_ID": "x", "SSH_AUTH_SOCK": "/tmp/s", "RANDOM_VALUE": "x",
        ]
        #expect(ShellEnvironment.persistable(env) == [
            "PATH": "/a", "LANG": "es_ES.UTF-8", "LC_CTYPE": "UTF-8", "NVM_DIR": "/n", "JAVA_HOME": "/j",
        ])
    }
}

@Suite struct URLTests {
    @Test func pullRequestURLs() {
        let bitbucket = URL(string: "https://bitbucket.org/acme/widgets")!
        #expect(Repository.pullRequestURL(web: bitbucket, branch: "feature/PROJ-1070")?.absoluteString
            == "https://bitbucket.org/acme/widgets/pull-requests/new?source=feature/PROJ-1070&t=1")
        let github = URL(string: "https://github.com/a/b")!
        #expect(Repository.pullRequestURL(web: github, branch: "x")?.absoluteString == "https://github.com/a/b/compare/x?expand=1")
        #expect(Repository.pullRequestURL(web: github, branch: "fix#1")?.absoluteString == "https://github.com/a/b/compare/fix%231?expand=1")
        #expect(Repository.pullRequestURL(web: URL(string: "https://gitlab.com/a/b")!, branch: "feature/x")?.absoluteString
            == "https://gitlab.com/a/b/-/merge_requests/new?merge_request%5Bsource_branch%5D=feature/x")
        #expect(Repository.pullRequestURL(web: URL(string: "https://gitlab.example.com/a/b")!, branch: "x") != nil)
        #expect(Repository.pullRequestURL(web: URL(string: "https://git.example.com/a/b")!, branch: "x") == nil)
        #expect(Repository.HostingService(webURL: URL(string: "https://github.example.com/a/b")!) == .github)
    }
}

@Suite struct RunnerTests {
    let tmp = FileManager.default.temporaryDirectory

    func sh(_ command: String, input: Data? = nil) -> ChildProcess {
        ChildProcess(
            executable: URL(fileURLWithPath: "/bin/sh"), arguments: ["-c", command],
            directory: tmp, environment: TestGit.environment, input: input
        )
    }

    @Test func timeoutStopsTheProcess() async throws {
        let elapsed = await measure {
            await #expect(throws: ChildProcess.Failure.timedOut) {
                try await ChildProcess(
                    executable: URL(fileURLWithPath: "/bin/sleep"), arguments: ["5"],
                    directory: tmp, environment: [:], input: nil
                ).run(timeout: .milliseconds(100))
            }
        }
        #expect(elapsed < 3)
        #expect(GitError(arguments: ["push"], exitCode: -1, stderr: GitError.timeoutMarker).kind == .timeout)
    }

    @Test func idleTimeoutOnlyFiresWithoutOutput() async throws {
        await #expect(throws: ChildProcess.Failure.timedOut) {
            try await sh("sleep 5").run(limits: .init(idleTimeout: .milliseconds(200)))
        }
        // Prints every 50 ms for at least a second, longer than the idle limit in total but never idle for that long.
        // The limit leaves a wide margin because spawning `sleep` can stall on a loaded machine.
        let output = try await sh("i=0; while [ $i -lt 20 ]; do echo x; sleep 0.05; i=$((i+1)); done")
            .run(limits: .init(idleTimeout: .milliseconds(900)))
        #expect(output.exitCode == 0)
        #expect(output.stdout.count == 40)
    }

    /// Cancelling stops the whole process group, including children that keep the pipes open.
    @Test func cancellationStopsDescendants() async throws {
        let process = sh("sleep 9.1234 & sleep 9.1234")
        let task = Task { try await process.run() }
        try await Task.sleep(for: .milliseconds(200))
        #expect(try await TestGit.isRunning("sleep 9.1234"))
        let elapsed = await measure {
            task.cancel()
            let result = await task.result
            #expect(throws: CancellationError.self) { try result.get() }
        }
        #expect(elapsed < 4)
        #expect(try await !TestGit.isRunning("sleep 9.1234"))
    }

    @Test func cancelledBeforeStartDoesNotRun() async throws {
        let task = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return try await sh("echo ran").run()
        }
        await #expect(throws: CancellationError.self) { try await task.value }
    }

    /// Once the child exits, a descendant holding the pipes delays the result at most `drainGrace`.
    @Test func lingeringDescendantDoesNotBlock() async throws {
        var output: ChildProcess.Output?
        let elapsed = try await measure { output = try await sh("sleep 6.2345 & echo done").run() }
        #expect(elapsed < 5)
        #expect(output.map { String(decoding: $0.stdout, as: UTF8.self) } == "done\n")
        try await TestGit.shell("pkill -f 'sleep 6.2345' || true")
    }

    /// The exit event can arrive before the child is waitable; every process must still be reaped.
    @Test func manyConcurrentProcessesAllFinish() async throws {
        let codes = try await withThrowingTaskGroup(of: Int32.self) { group in
            for index in 0..<40 {
                group.addTask { try await sh(index % 2 == 0 ? "exit 3" : "sleep 0.1; echo x").run().exitCode }
            }
            return try await group.reduce(into: [Int32]()) { $0.append($1) }
        }
        #expect(codes.count == 40 && codes.filter { $0 == 3 }.count == 20)
    }

    @Test func readsLargeOutputOnBothPipes() async throws {
        let output = try await sh("head -c 300000 /dev/zero; head -c 200000 /dev/zero >&2").run()
        #expect(output.stdout.count == 300_000)
        #expect(output.stderr.count == 200_000)
    }

    @Test func outputLimitTruncatesAndStops() async throws {
        var output: ChildProcess.Output?
        let elapsed = try await measure {
            output = try await sh("yes 0123456789").run(limits: .init(maxOutputBytes: 1000))
        }
        #expect(elapsed < 4)
        #expect(output?.truncated == true)
        #expect(output?.stdout.count == 1000)
    }

    @Test func writesInputAndSurvivesClosedStdin() async throws {
        let input = Data(repeating: 65, count: 200_000)
        #expect(try await sh("cat", input: input).run().stdout == input)
        // The child exits without reading: the write fails with EPIPE instead of killing the test process.
        let output = try await sh("exit 0", input: Data(repeating: 65, count: 1_000_000)).run()
        #expect(output.exitCode == 0)
    }

    @Test func childLeadsItsOwnProcessGroup() async throws {
        let output = try await sh("echo $$ $(ps -o pgid= -p $$)").run()
        let fields = String(decoding: output.stdout, as: UTF8.self).split(separator: " ").map {
            $0.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        #expect(fields.count == 2 && fields[0] == fields[1])
    }

    @Test func reportsExitCodesAndLaunchFailures() async throws {
        #expect(try await sh("exit 3").run().exitCode == 3)
        await #expect(throws: GitError.self) {
            try await TestGit.runner.run(["status"], in: URL(fileURLWithPath: "/nonexistent-\(UUID().uuidString)"))
        }
    }

    @Test func gitTimeoutStopsHooks() async throws {
        let repo = try await TestGit.initRepository(at: TestGit.temporaryFolder())
        try TestGit.script("sleep 9.2345 & sleep 9.2345", at: repo.url.appending(path: ".git/hooks/pre-commit"))
        try TestGit.write("x\n", to: "x.txt", in: repo)
        try await repo.stageAll()
        let elapsed = await measure {
            await #expect {
                try await TestGit.runner.run(["commit", "-m", "x"], in: repo.url, timeout: .milliseconds(300))
            } throws: { ($0 as? GitError)?.kind == .timeout }
        }
        #expect(elapsed < 4)
        #expect(try await !TestGit.isRunning("sleep 9.2345"))
    }

    @Test func environmentForGit() {
        let env = GitRunner.childEnvironment(from: [
            "PATH": "/bin", "GIT_DIR": "/elsewhere", "GIT_INDEX_FILE": "/elsewhere/index", "GIT_LITERAL_PATHSPECS": "1",
            "LC_ALL": "es_ES.UTF-8", "LANGUAGE": "es",
        ])
        #expect(env["GIT_DIR"] == nil && env["GIT_INDEX_FILE"] == nil && env["GIT_LITERAL_PATHSPECS"] == nil)
        #expect(env["LC_ALL"] == nil && env["LANGUAGE"] == nil)
        #expect(env["LC_CTYPE"] == "es_ES.UTF-8" && env["LC_MESSAGES"] == "C")
        #expect(env["GIT_TERMINAL_PROMPT"] == "0" && env["PATH"] == "/bin")
        #expect(GitRunner.childEnvironment(from: [:])["LC_CTYPE"] == "UTF-8")
        #expect(GitRunner.childEnvironment(from: ["LANG": "en_US.UTF-8"])["LC_CTYPE"] == nil)
    }

    /// A quiet `pre-push` hook is not "the remote": the message says how long git printed nothing.
    @Test func timeoutMessagesNameTheSilence() {
        let idle = GitError.timedOut(arguments: ["push"], silence: .seconds(900))
        #expect(idle.kind == .timeout && idle.errorDescription?.contains("15") == true)
        #expect(GitError.timedOut(arguments: ["fetch"], silence: .seconds(30)).errorDescription?.contains("30") == true)
        #expect(GitError.timedOut(arguments: ["x"], silence: nil).errorDescription?.isEmpty == false)
    }

    /// The first `git` on the shell's `PATH` is used (Homebrew, MacPorts, Nix); Apple's shim means the real one.
    @Test func gitFromThePath() throws {
        let folder = try TestGit.temporaryFolder("path")
        let fake = folder.appending(path: "bin/git")
        try TestGit.script("exit 0", at: fake)
        try FileManager.default.createDirectory(at: folder.appending(path: "empty/git"), withIntermediateDirectories: true)
        let path = "relative:\(folder.appending(path: "empty").path):\(folder.appending(path: "bin").path):/usr/bin"
        #expect(GitRunner.executable(searching: path).path == fake.path)
        #expect(GitRunner.executable(searching: "/usr/bin:\(folder.appending(path: "bin").path)") == GitRunner.defaultExecutable)
        #expect(GitRunner.executable(searching: nil) == GitRunner.defaultExecutable)
    }

    @Test func hookFailuresAreClassified() {
        #expect(GitError.classify("husky - pre-commit script failed (code 1)") == .hookFailed)
        #expect(GitError.classify("husky - pre-commit hook exited with code 1 (error)") == .hookFailed)
    }
}

@Suite struct SwitchToBranchTests {
    @Test func switchesUsingLocalOrRemote() async throws {
        let (repo, _) = try await RepositoryTests.makeRepo()
        try await repo.createBranch("PROJ-20")
        try await repo.push()
        try await repo.checkout(branchNamed: "devel")
        #expect(try await repo.switchToBranch(named: "devel") == .alreadyOnBranch)
        #expect(try await repo.switchToBranch(named: "PROJ-20") == .switched)
        #expect(try await repo.switchToBranch(named: "does-not-exist") == .notFound)

        try await repo.checkout(branchNamed: "devel")
        try await TestGit.runner.run(["branch", "-D", "PROJ-20"], in: repo.url)
        #expect(try await repo.switchToBranch(named: "PROJ-20") == .switched)
        #expect(try await repo.status().head.upstream == "origin/PROJ-20")
    }

    @Test func findsRemoteBranchesWithSlashes() async throws {
        let (repo, _) = try await RepositoryTests.makeRepo()
        try await repo.createBranch("feature/PROJ-21")
        try await repo.push()
        try await repo.checkout(branchNamed: "devel")
        try await TestGit.runner.run(["branch", "-D", "feature/PROJ-21"], in: repo.url)
        #expect(try await repo.switchToBranch(named: "feature/PROJ-21") == .switched)
        #expect(try await repo.status().head.upstream == "origin/feature/PROJ-21")
        // Typed names are never options.
        #expect(try await repo.switchToBranch(named: "--orphan=x") == .notFound)
    }
}
