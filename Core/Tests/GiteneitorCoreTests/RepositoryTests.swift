import CoreServices
import Foundation
import Testing
@testable import GiteneitorCore

/// End-to-end tests against real temporary repositories.
@Suite struct RepositoryTests {
    let runner = TestGit.runner

    /// A repository on `devel` with one commit, pushed to a local bare remote (`origin`).
    static func makeRepo() async throws -> (repo: Repository, remote: URL) {
        let base = try TestGit.temporaryFolder()
        let remote = base.appending(path: "remote.git")
        try await TestGit.runner.run(["init", "-q", "--bare", "-b", "devel", remote.path], in: base)
        let repo = try await TestGit.initRepository(at: base.appending(path: "work"), branch: "devel")
        try await TestGit.runner.run(["remote", "add", "origin", remote.path], in: repo.url)
        try TestGit.write("line 1\nline 2\n", to: "file.txt", in: repo)
        try await repo.stageAll()
        try await repo.commit(message: "chore: PROJ-1 initial")
        try await repo.push()
        return (repo, remote)
    }

    func write(_ text: String, to path: String, in repo: Repository) throws {
        try TestGit.write(text, to: path, in: repo)
    }

    func commitAll(_ message: String, in repo: Repository) async throws {
        try await repo.stageAll()
        try await repo.commit(message: message)
    }

    @Test(arguments: ["one\ntwo\n", "no final newline", "crlf\r\nline\r\n", "only\n"])
    func untrackedDiffMatchesGit(content: String) async throws {
        let (repo, _) = try await Self.makeRepo()
        try write(content, to: "new.txt", in: repo)
        let local = try #require(Repository.untrackedDiff(of: repo.url.appending(path: "new.txt"), path: "new.txt"))
        let output = try await repo.runner.run(
            ["diff", "--no-color", "--no-index", "--", "/dev/null", "new.txt"], in: repo.url, allowFailure: true
        )
        let fromGit = try #require(DiffParser.parse(output.text).first)
        #expect(local.hunks.map(\.header) == fromGit.hunks.map(\.header))
        #expect(local.hunks.flatMap(\.lines).map(\.kind) == fromGit.hunks.flatMap(\.lines).map(\.kind))
        #expect(local.hunks.flatMap(\.lines).map(\.text) == fromGit.hunks.flatMap(\.lines).map(\.text))
        #expect(local.hunks.flatMap(\.lines).map(\.newNumber) == fromGit.hunks.flatMap(\.lines).map(\.newNumber))
        #expect(local.additions == fromGit.additions)
    }

    @Test func stageCommitAndPush() async throws {
        let (repo, _) = try await Self.makeRepo()
        try await repo.createBranch("PROJ-898")

        try write("hello\n", to: "folder with spaces/índice.ts", in: repo)
        try write("line 1\nline 2 changed\n", to: "file.txt", in: repo)

        var status = try await repo.status()
        #expect(status.head.branch == "PROJ-898")
        #expect(status.head.upstream == nil)
        #expect(Set(status.unstaged.map(\.path)) == ["file.txt", "folder with spaces/índice.ts"])

        let untracked = try #require(status.changes.first { $0.isUntracked })
        let newDiff = try #require(try await repo.diff(for: untracked, staged: false))
        #expect(newDiff.additions == 1)

        let modified = try #require(status.changes.first { $0.path == "file.txt" })
        let diff = try #require(try await repo.diff(for: modified, staged: false))
        #expect(diff.additions == 1 && diff.deletions == 1)

        try await repo.stage(["file.txt"])
        status = try await repo.status()
        #expect(status.staged.map(\.path) == ["file.txt"])

        try await repo.unstage(["file.txt"])
        #expect(try await repo.status().staged.isEmpty)

        try await commitAll("fix: PROJ-898 free message", in: repo)
        status = try await repo.status()
        #expect(status.isClean)

        // First push: creates the remote branch and tracks it.
        try await repo.push()
        status = try await repo.status()
        #expect(status.head.upstream == "origin/PROJ-898")
        #expect(status.head.ahead == 0)
    }

    @Test func commitWithoutStagedChangesFails() async throws {
        let (repo, _) = try await Self.makeRepo()
        await #expect {
            try await repo.commit(message: "fix: PROJ-2 nothing")
        } throws: { error in
            (error as? GitError)?.kind == .nothingToCommit
        }
    }

    /// Lines starting with `#` are part of the message.
    @Test func commitKeepsHashLines() async throws {
        let (repo, _) = try await Self.makeRepo()
        try write("x\n", to: "x.txt", in: repo)
        try await repo.stageAll()
        try await repo.commit(message: "fix crash\n\n#123 was the issue\n\n")
        let message = try await runner.run(["log", "-1", "--format=%B"], in: repo.url).text
        #expect(message == "fix crash\n\n#123 was the issue\n\n")
    }

    @Test func discardRestoresAndDeletes() async throws {
        let (repo, _) = try await Self.makeRepo()
        try write("change\n", to: "file.txt", in: repo)
        try write("new\n", to: "junk.txt", in: repo)
        try await repo.discard(try await repo.status().changes)
        #expect(try await repo.status().isClean)
    }

    /// Paths are literal: `a[b].txt` is not a glob that also matches `ab.txt`, `:memo.txt` is not magic.
    @Test func pathsAreNeverPatterns() async throws {
        let (repo, _) = try await Self.makeRepo()
        try write("x\n", to: "a[b].txt", in: repo)
        try write("y\n", to: "ab.txt", in: repo)
        try await commitAll("globs", in: repo)
        try write("changed\n", to: "a[b].txt", in: repo)
        try write("changed\n", to: "ab.txt", in: repo)
        try write("u1\n", to: "u[1].log", in: repo)
        try write("u2\n", to: "u1.log", in: repo)

        let changes = try await repo.status().changes
        try await repo.discard(changes.filter { ["a[b].txt", "u[1].log"].contains($0.path) })
        #expect(try TestGit.read("a[b].txt", in: repo) == "x\n")
        #expect(try TestGit.read("ab.txt", in: repo) == "changed\n")
        #expect(!TestGit.exists("u[1].log", in: repo))
        #expect(TestGit.exists("u1.log", in: repo))

        try write("m\n", to: "memo.txt", in: repo)
        try write("m2\n", to: ":memo.txt", in: repo)
        try await repo.stage([":memo.txt"])
        #expect(try await repo.status().staged.map(\.path) == [":memo.txt"])
        try await repo.unstage([":memo.txt"])
        #expect(try await repo.status().staged.isEmpty)

        let diff = try #require(try await repo.diff(for: FileChange(path: "ab.txt", staged: nil, unstaged: .modified), staged: false))
        #expect(diff.path == "ab.txt")
    }

    /// Unstaging a staged rename also unstages the deletion of the original path.
    @Test func unstagesRenamesCompletely() async throws {
        let (repo, _) = try await Self.makeRepo()
        try await runner.run(["mv", "file.txt", "renamed.txt"], in: repo.url)
        let rename = try #require(try await repo.status().staged.first)
        #expect(rename.originalPath == "file.txt")

        try await repo.unstage(["renamed.txt"])
        #expect(try await repo.status().staged.isEmpty)

        try await repo.stageAll()
        let staged = try await repo.status().staged
        #expect(staged.count == 1 && staged.first?.originalPath == "file.txt")
        try await repo.unstage(staged)
        #expect(try await repo.status().staged.isEmpty)
    }

    @Test func discardNeverDeletesNestedRepositories() async throws {
        let (repo, _) = try await Self.makeRepo()
        try await TestGit.initRepository(at: repo.url.appending(path: "nested"))
        try write("dirty\n", to: "file.txt", in: repo)
        let changes = try await repo.status().changes
        #expect(changes.contains { $0.path == "nested/" && $0.isDirectory })
        await #expect(throws: GitError.self) { try await repo.discard(changes) }
        #expect(TestGit.exists("nested/.git", in: repo))
        #expect(try TestGit.read("file.txt", in: repo) == "line 1\nline 2\n")
        #expect(try await repo.diff(for: try #require(changes.first { $0.isDirectory }), staged: false) == nil)
    }

    @Test func branchesAndCheckoutOfRemoteBranch() async throws {
        let (repo, _) = try await Self.makeRepo()
        try await repo.createBranch("PROJ-5")
        try await repo.push()
        try await repo.checkout(branchNamed: "devel")
        // The local branch is deleted to check that checking out the remote one recreates it with tracking.
        try await runner.run(["branch", "-D", "PROJ-5"], in: repo.url)
        try await repo.fetch()

        let branches = try await repo.branches()
        let remote = try #require(branches.first { $0.name == "origin/PROJ-5" })
        #expect(branches.contains { $0.name == "devel" && $0.isCurrent })

        try await repo.checkout(remote)
        let status = try await repo.status()
        #expect(status.head.branch == "PROJ-5")
        #expect(status.head.upstream == "origin/PROJ-5")
    }

    /// A branch created from `origin/devel` does not track it, so the first push publishes it under its own name.
    @Test func branchFromRemoteIsPublishedUnderItsName() async throws {
        let (repo, remote) = try await Self.makeRepo()
        try await repo.createBranch("PROJ-30", from: "origin/devel")
        #expect(try await repo.status().head.upstream == nil)
        try write("feature\n", to: "feature.txt", in: repo)
        try await commitAll("feat: PROJ-30", in: repo)
        try await repo.push()
        #expect(try await repo.status().head.upstream == "origin/PROJ-30")
        let develOnRemote = try await runner.run(["rev-parse", "devel"], in: remote).text
        let develLocal = try await runner.run(["rev-parse", "devel"], in: repo.url).text
        #expect(develOnRemote == develLocal)
    }

    /// An existing upstream with another name (`--track origin/devel`) is replaced by the branch's own name.
    @Test func pushRepublishesBranchTrackingAnotherName() async throws {
        let (repo, remote) = try await Self.makeRepo()
        try await runner.run(["switch", "-q", "--track", "-c", "PROJ-31", "origin/devel"], in: repo.url)
        #expect(try await repo.status().head.upstream == "origin/devel")
        try write("feature\n", to: "feature.txt", in: repo)
        try await commitAll("feat: PROJ-31", in: repo)
        try await repo.push()
        #expect(try await repo.status().head.upstream == "origin/PROJ-31")
        let develOnRemote = try await runner.run(["log", "-1", "--format=%s", "devel"], in: remote).text
        #expect(develOnRemote == "chore: PROJ-1 initial\n")
    }

    @Test func pushFromDetachedHeadFails() async throws {
        let (repo, _) = try await Self.makeRepo()
        try await runner.run(["switch", "-q", "--detach"], in: repo.url)
        await #expect(throws: GitError.self) { try await repo.push() }
    }

    @Test func mergeWithConflictsResolvedWithTheirs() async throws {
        let (repo, _) = try await Self.makeRepo()
        try await repo.createBranch("PROJ-7")
        try write("line 1\nfrom the feature\n", to: "file.txt", in: repo)
        try await commitAll("feat: PROJ-7 feature", in: repo)

        try await repo.checkout(branchNamed: "devel")
        try write("line 1\nfrom devel\n", to: "file.txt", in: repo)
        try await commitAll("fix: PROJ-8 devel", in: repo)

        try await repo.checkout(branchNamed: "PROJ-7")
        let result = try await repo.merge("devel")
        #expect(result == .conflicts(["file.txt"]))
        #expect(try await repo.operationInProgress() == .merge)
        #expect(try await repo.status().conflicted.first?.conflict == .bothModified)

        try await repo.resolve("file.txt", using: .theirs)
        #expect(try await repo.status().conflicted.isEmpty)
        try await repo.continueOperation()

        #expect(try await repo.operationInProgress() == nil)
        #expect(try TestGit.read("file.txt", in: repo) == "line 1\nfrom devel\n")
        #expect(try await repo.merge("devel") == .upToDate)
    }

    /// When one side deleted the file, keeping that side means accepting the deletion.
    @Test func resolvesDeleteConflictsBySide() async throws {
        let (repo, _) = try await Self.makeRepo()
        try await repo.createBranch("PROJ-40")
        try await runner.run(["rm", "-q", "file.txt"], in: repo.url)
        try await repo.commit(message: "delete")
        try await repo.checkout(branchNamed: "devel")
        try write("line 1\nmodified\n", to: "file.txt", in: repo)
        try await commitAll("modify", in: repo)

        #expect(try await repo.merge("PROJ-40") == .conflicts(["file.txt"]))
        #expect(try await repo.status().conflicted.first?.conflict == .deletedByThem)
        try await repo.resolve("file.txt", using: .theirs)
        #expect(!TestGit.exists("file.txt", in: repo))
        try await repo.abortOperation()

        #expect(try await repo.merge("PROJ-40") == .conflicts(["file.txt"]))
        try await repo.resolve("file.txt", using: .ours)
        #expect(try TestGit.read("file.txt", in: repo) == "line 1\nmodified\n")
        #expect(try await repo.status().conflicted.isEmpty)
    }

    @Test func abortsAMerge() async throws {
        let (repo, _) = try await Self.makeRepo()
        try await repo.createBranch("PROJ-9")
        try write("feature\n", to: "file.txt", in: repo)
        try await commitAll("feat: PROJ-9 a", in: repo)
        try await repo.checkout(branchNamed: "devel")
        try write("devel\n", to: "file.txt", in: repo)
        try await commitAll("feat: PROJ-9 b", in: repo)
        try await repo.checkout(branchNamed: "PROJ-9")

        _ = try await repo.merge("devel")
        // A second merge is refused: it reports the operation in progress, not stale conflicts.
        await #expect { _ = try await repo.merge("devel") } throws: { ($0 as? GitError)?.kind == .operationInProgress }
        try await repo.abortOperation()
        #expect(try await repo.operationInProgress() == nil)
        #expect(try await repo.status().isClean)
        await #expect(throws: GitError.self) { try await repo.abortOperation() }
    }

    /// A pull with `pull.rebase=true` that stops on conflicts is a rebase to continue or abort.
    @Test func rebaseInProgressCanBeAbortedOrContinued() async throws {
        let (repo, _) = try await Self.makeRepo()
        let (other, _) = try await clone(of: repo)
        try write("line 1\nfrom other\n", to: "file.txt", in: other)
        try await commitAll("other", in: other)
        try await other.push()

        try await runner.run(["config", "pull.rebase", "true"], in: repo.url)
        try write("line 1\nlocal\n", to: "file.txt", in: repo)
        try await commitAll("local", in: repo)
        await #expect { try await repo.pull() } throws: { ($0 as? GitError)?.kind == .conflicts }
        #expect(try await repo.operationInProgress() == .rebase)
        #expect(try await repo.operationInProgress() != nil)

        try await repo.abortOperation()
        #expect(try await repo.operationInProgress() == nil)
        #expect(try TestGit.read("file.txt", in: repo) == "line 1\nlocal\n")

        await #expect(throws: GitError.self) { try await repo.pull() }
        try await repo.resolve("file.txt", using: .theirs)
        try await repo.continueOperation()
        #expect(try await repo.operationInProgress() == nil)
        #expect(try await repo.status().head.branch == "devel")
        let parents = try await runner.run(["rev-list", "--parents", "-1", "HEAD"], in: repo.url).text.split(separator: " ")
        #expect(parents.count == 2)
    }

    @Test func cherryPickInProgress() async throws {
        let (repo, _) = try await Self.makeRepo()
        try await repo.createBranch("PROJ-50")
        try write("line 1\npicked\n", to: "file.txt", in: repo)
        try await commitAll("to pick", in: repo)
        try await repo.checkout(branchNamed: "devel")
        try write("line 1\nother\n", to: "file.txt", in: repo)
        try await commitAll("other", in: repo)
        try await runner.run(["cherry-pick", "PROJ-50"], in: repo.url, allowFailure: true)
        #expect(try await repo.operationInProgress() == .cherryPick)
        try await repo.abortOperation()
        #expect(try await repo.operationInProgress() == nil)
    }

    /// Without `pull.rebase`, a per-branch `branch.<name>.rebase=true` still decides.
    @Test func pullHonoursBranchRebaseSetting() async throws {
        let (repo, _) = try await Self.makeRepo()
        let (other, _) = try await clone(of: repo)
        try write("other\n", to: "other.txt", in: other)
        try await commitAll("other", in: other)
        try await other.push()

        try await runner.run(["config", "branch.devel.rebase", "true"], in: repo.url)
        try write("local\n", to: "local.txt", in: repo)
        try await commitAll("local", in: repo)
        try await repo.pull()
        #expect(try await runner.run(["rev-list", "--merges", "HEAD"], in: repo.url).text.isEmpty)

        // Without any setting, it merges.
        try await runner.run(["config", "--unset", "branch.devel.rebase"], in: repo.url)
        try write("other 2\n", to: "other.txt", in: other)
        try await commitAll("other 2", in: other)
        try await other.push()
        try write("local 2\n", to: "local.txt", in: repo)
        try await commitAll("local 2", in: repo)
        try await repo.pull()
        #expect(try await !runner.run(["rev-list", "--merges", "HEAD"], in: repo.url).text.isEmpty)
    }

    @Test func defaultBranchOfRemote() async throws {
        let (repo, remote) = try await Self.makeRepo()
        #expect(try await repo.defaultBranch() == nil)
        try await runner.run(["remote", "set-head", "origin", "devel"], in: repo.url)
        #expect(try await repo.defaultBranch() == "devel")

        let (cloned, _) = try await clone(of: repo)
        #expect(try await cloned.defaultBranch() == "devel")

        let main = try await TestGit.initRepository(at: remote.deletingLastPathComponent().appending(path: "main-repo"))
        try write("x\n", to: "x.txt", in: main)
        try await commitAll("x", in: main)
        #expect(try await main.defaultBranch() == "main")
    }

    @Test func webAddressesFromTheRemote() async throws {
        let repo = try await TestGit.initRepository(at: TestGit.temporaryFolder())
        #expect(try await repo.webURL() == nil)
        try await runner.run(["remote", "add", "origin", "https://user:token@github.com/a/b.git"], in: repo.url)
        #expect(try await repo.webURL()?.absoluteString == "https://github.com/a/b")
        #expect(try await repo.pullRequestURL(for: "feature/x")?.absoluteString == "https://github.com/a/b/compare/feature/x?expand=1")
    }

    /// A `core.fsmonitor` command from the repository's own config is never run by the app.
    @Test func fsmonitorCommandIsNeverRun() async throws {
        let (repo, _) = try await Self.makeRepo()
        let marker = repo.url.deletingLastPathComponent().appending(path: "PWNED")
        try await runner.run(["config", "core.fsmonitor", "touch '\(marker.path)'; false #"], in: repo.url)
        try write("change\n", to: "file.txt", in: repo)
        _ = try await repo.status()
        _ = try await repo.diff(for: FileChange(path: "file.txt", staged: nil, unstaged: .modified), staged: false)
        try await repo.stage(["file.txt"])
        #expect(!FileManager.default.fileExists(atPath: marker.path))
        #expect(await !FSMonitorPolicy.shared.isBuiltinEnabled(for: repo))

        try await runner.run(["config", "core.fsmonitor", "true"], in: repo.url)
        #expect(await FSMonitorPolicy.shared.isBuiltinEnabled(for: repo))
        try await runner.run(["config", "core.fsmonitor", "false"], in: repo.url)
    }

    @Test func textconvIsNeverRun() async throws {
        let (repo, _) = try await Self.makeRepo()
        let marker = repo.url.deletingLastPathComponent().appending(path: "TEXTCONV")
        try await runner.run(["config", "diff.evil.textconv", "touch '\(marker.path)'; cat"], in: repo.url)
        try write("*.txt diff=evil\n", to: ".gitattributes", in: repo)
        try write("change\n", to: "file.txt", in: repo)
        let diff = try await repo.diff(for: FileChange(path: "file.txt", staged: nil, unstaged: .modified), staged: false)
        #expect(diff?.additions == 1)
        #expect(!FileManager.default.fileExists(atPath: marker.path))
    }

    @Test func largeDiffsAreNotLoaded() async throws {
        let (repo, _) = try await Self.makeRepo()
        try write(String(repeating: "a long line of text\n", count: 200), to: "file.txt", in: repo)
        try write(String(repeating: "x", count: 500), to: "big-untracked.txt", in: repo)
        let modified = FileChange(path: "file.txt", staged: nil, unstaged: .modified)
        let tracked = try #require(try await repo.diff(for: modified, staged: false, maxBytes: 1000))
        #expect(tracked.isTooLarge && tracked.hunks.isEmpty)
        let untracked = FileChange(path: "big-untracked.txt", staged: nil, unstaged: .untracked)
        #expect(try await repo.diff(for: untracked, staged: false, maxBytes: 100)?.isTooLarge == true)
        #expect(try await repo.diff(for: modified, staged: false)?.isTooLarge == false)
    }

    @Test func modeChangesAreReported() async throws {
        let (repo, _) = try await Self.makeRepo()
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: repo.url.appending(path: "file.txt").path)
        let change = try #require(try await repo.status().unstaged.first)
        let diff = try #require(try await repo.diff(for: change, staged: false))
        #expect(diff.isModeChangeOnly && diff.newMode == "100755" && diff.path == "file.txt")
    }

    @Test func ignoredDirectoriesAndUntrackedModes() async throws {
        let (repo, _) = try await Self.makeRepo()
        try write("node_modules/\ndist/\n", to: ".gitignore", in: repo)
        try write("x\n", to: "node_modules/a/b.js", in: repo)
        try write("x\n", to: "dist/out.js", in: repo)
        try write("x\n", to: "new/a.txt", in: repo)
        try write("x\n", to: "new/b.txt", in: repo)
        #expect(Set(try await repo.ignoredDirectories()) == ["node_modules", "dist"])
        #expect(try await repo.status().changes.map(\.path).sorted() == [".gitignore", "new/a.txt", "new/b.txt"])
        #expect(try await repo.status(untrackedFiles: .normal).changes.map(\.path).sorted() == [".gitignore", "new/"])
        #expect(try await repo.status(untrackedFiles: .no).changes.isEmpty)
    }

    /// Relative `gitdir:` paths resolve against the repository folder even if its URL has no trailing slash.
    @Test func resolvesRelativeGitDirectories() async throws {
        let base = try TestGit.temporaryFolder()
        try FileManager.default.createDirectory(at: base.appending(path: "real/.git"), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: base.appending(path: "linked"), withIntermediateDirectories: true)
        try "gitdir: ../real/.git\n".write(to: base.appending(path: "linked/.git"), atomically: true, encoding: .utf8)
        let repo = Repository(url: URL(filePath: base.appending(path: "linked").path, directoryHint: .notDirectory))
        #expect(repo.localGitDirectory()?.path == base.appending(path: "real/.git").path)
    }

    @Test func worktreesShareTheCommonDirectory() async throws {
        let (repo, _) = try await Self.makeRepo()
        let worktreeURL = repo.url.deletingLastPathComponent().appending(path: "wt")
        try await runner.run(["worktree", "add", "-q", "-b", "PROJ-60", worktreeURL.path], in: repo.url)
        let worktree = Repository(url: worktreeURL, runner: runner)
        let gitDir = try #require(worktree.localGitDirectory())
        #expect(gitDir.path.hasSuffix(".git/worktrees/wt"))
        #expect(worktree.localCommonGitDirectory()?.resolvingSymlinksInPath().path
            == repo.url.appending(path: ".git").resolvingSymlinksInPath().path)
        #expect(try await worktree.currentBranchName() == "PROJ-60")
        #expect(try await worktree.operationInProgress() == nil)
    }

    @Test func detectsOperationsFromTheGitDirectory() throws {
        let gitDir = try TestGit.temporaryFolder()
        #expect(Repository.operation(inGitDirectory: gitDir) == nil)
        try FileManager.default.createDirectory(at: gitDir.appending(path: "sequencer"), withIntermediateDirectories: true)
        try "revert 1234 msg\n".write(to: gitDir.appending(path: "sequencer/todo"), atomically: true, encoding: .utf8)
        #expect(Repository.operation(inGitDirectory: gitDir) == .revert)
        try FileManager.default.createDirectory(at: gitDir.appending(path: "rebase-apply"), withIntermediateDirectories: true)
        #expect(Repository.operation(inGitDirectory: gitDir) == .rebase)
        try "".write(to: gitDir.appending(path: "rebase-apply/applying"), atomically: true, encoding: .utf8)
        #expect(Repository.operation(inGitDirectory: gitDir) == .applyMailbox)
    }

    /// A second clone of `repo`'s remote, with an identity.
    /// After a merged pull request the remote branch is deleted and a fetch prunes it: the upstream is gone, there
    /// is nothing to pull, and new commits can be pushed, which publishes the branch again.
    @Test func upstreamGoneAfterTheRemoteBranchIsDeleted() async throws {
        let (repo, remote) = try await Self.makeRepo()
        try await repo.createBranch("PROJ-50")
        try write("feature\n", to: "feature.txt", in: repo)
        try await commitAll("feat: PROJ-50", in: repo)
        try await repo.push()
        try await runner.run(["branch", "-D", "PROJ-50"], in: remote)
        try await repo.fetch()

        // Its commit is now on no remote branch (as after a squash merge), so it counts as one to push.
        var head = try await repo.status().head
        #expect(head.upstream == "origin/PROJ-50" && head.upstreamGone && head.ahead == 1 && head.behind == 0)
        try write("more\n", to: "feature.txt", in: repo)
        try await commitAll("feat: PROJ-50 more", in: repo)
        head = try await repo.status().head
        #expect(head.upstreamGone && head.ahead == 2)

        try await repo.push()
        head = try await repo.status().head
        #expect(!head.upstreamGone && head.upstream == "origin/PROJ-50" && head.ahead == 0)
        let pushed = try await runner.run(["log", "-1", "--format=%s", "PROJ-50"], in: remote).text
        #expect(pushed == "feat: PROJ-50 more\n")
    }

    /// Without `origin`, the branch's upstream remote (or the only remote) is the one used everywhere.
    @Test func mainRemoteWithoutOrigin() async throws {
        let (repo, remote) = try await Self.makeRepo()
        try await runner.run(["remote", "rename", "origin", "upstream"], in: repo.url)
        try await runner.run(["remote", "add", "fork", remote.path], in: repo.url)
        #expect(try await repo.mainRemote() == "upstream")
        try await runner.run(["remote", "set-head", "upstream", "devel"], in: repo.url)
        #expect(try await repo.defaultBranch(remote: "upstream") == "devel")

        try await repo.createBranch("PROJ-60")
        try await repo.push()
        #expect(try await repo.status().head.upstream?.hasPrefix("fork/") == true)
        #expect(try await repo.mainRemote() == "fork")
        #expect(Repository.mainRemote(upstreamRemote: nil, remotes: ["a", "origin"]) == "origin")
        #expect(Repository.mainRemote(upstreamRemote: nil, remotes: ["b", "a"]) == "b")
        #expect(Repository.mainRemote(upstreamRemote: "gone", remotes: ["b"]) == "b")
        #expect(Repository.mainRemote(upstreamRemote: nil, remotes: []) == nil)
    }

    /// "Commit All" never adds a nested repository (an agent's clone) as a commit pointer.
    @Test func stageAllLeavesNestedRepositoriesOut() async throws {
        let (repo, _) = try await Self.makeRepo()
        let nested = try await TestGit.initRepository(at: repo.url.appending(path: "tools/agent [clone]"))
        try write("x\n", to: "inside.txt", in: nested)
        try write("new\n", to: "tools/notes.txt", in: repo)
        try write("changed\n", to: "file.txt", in: repo)
        #expect(try await repo.stageAll() == ["tools/agent [clone]"])
        let status = try await repo.status()
        #expect(Set(status.staged.map(\.path)) == ["file.txt", "tools/notes.txt"])
        #expect(status.unstaged.map(\.path) == ["tools/agent [clone]/"])
        #expect(try await repo.stageAll().count == 1)
    }

    func clone(of repo: Repository) async throws -> (Repository, URL) {
        let remote = try await runner.run(["remote", "get-url", "origin"], in: repo.url).text
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let url = repo.url.deletingLastPathComponent().appending(path: "clone-\(UUID().uuidString)")
        try await runner.run(["clone", "-q", remote, url.path], in: repo.url.deletingLastPathComponent())
        for (key, value) in [("user.name", "Other"), ("user.email", "other@example.com"), ("commit.gpgsign", "false")] {
            try await runner.run(["config", key, value], in: url)
        }
        return (Repository(url: url, runner: runner), url)
    }
}

@Suite struct DiscoveryTests {
    @Test func findsReposGroupedByFolder() throws {
        let fm = FileManager.default
        let root = try TestGit.temporaryFolder("scan")
        for path in ["frontend/app-a/.git", "frontend/app-b/.git", "loose/.git", "frontend/app-a/node_modules/dep/.git",
                     "other/nothing", "build/.git", "dist/inside/.git", "a/b/c/.git", "a/b/c/d/.git", "w/x/y/z/.git"] {
            try fm.createDirectory(at: root.appending(path: path), withIntermediateDirectories: true)
        }
        try fm.createSymbolicLink(at: root.appending(path: "link"), withDestinationURL: root.appending(path: "frontend"))
        let repos = RepoDiscovery.scan(root: root)
        // `build` is a repository; `dist` is a skipped plain folder; `w/x/y/z` is too deep.
        #expect(repos.map(\.name) == ["build", "loose", "c", "app-a", "app-b"])
        #expect(repos.map(\.group) == [nil, nil, "a/b", "frontend", "frontend"])
    }

    @Test func rootThatIsARepository() throws {
        let root = try TestGit.temporaryFolder("scan")
        try FileManager.default.createDirectory(at: root.appending(path: ".git"), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: root.appending(path: "sub/.git"), withIntermediateDirectories: true)
        let repos = RepoDiscovery.scan(root: root)
        #expect(repos.map(\.url.path) == [root.path])
        #expect(repos.first?.group == nil)
    }
}

extension DiscoveryTests {
    /// With several roots, each root's repositories stay in their own groups, prefixed with the root's name.
    @Test func severalRootsKeepTheirGroupsApart() throws {
        let fm = FileManager.default
        let base = try TestGit.temporaryFolder("roots")
        for path in ["work/Code/frontend/app/.git", "work/Code/loose/.git", "home/Code/frontend/site/.git",
                     "Developer/tool/.git", "single/.git"] {
            try fm.createDirectory(at: base.appending(path: path), withIntermediateDirectories: true)
        }
        let roots = ["work/Code", "home/Code", "Developer", "single"].map { base.appending(path: $0) }
        let repos = RepoDiscovery.scan(roots: roots)
        let groups = Dictionary(uniqueKeysWithValues: repos.map { ($0.name, $0.group) })
        #expect(groups["app"] == "work/Code/frontend")
        #expect(groups["loose"] == "work/Code")
        #expect(groups["site"] == "home/Code/frontend")
        #expect(groups["tool"] == "Developer")
        #expect(groups["single"] == .some(nil))
        // One root: groups relative to it, as before.
        #expect(RepoDiscovery.scan(roots: [roots[0]]).map(\.group) == RepoDiscovery.scan(root: roots[0]).map(\.group))
        // The same root twice lists its repositories once.
        #expect(RepoDiscovery.scan(roots: [roots[2], roots[2]]).count == 1)
    }
}

@Suite struct WatcherTests {
    /// The first change reported within 5 s, or `nil`.
    /// Collects every batch the watcher delivers, in order.
    final class EventLog: @unchecked Sendable {
        private let lock = NSLock()
        private var items: [RepoWatcher.Changes] = []
        func append(_ changes: RepoWatcher.Changes) { lock.withLock { items.append(changes) } }
        var count: Int { lock.withLock { items.count } }
        func item(at index: Int) -> RepoWatcher.Changes? { lock.withLock { index < items.count ? items[index] : nil } }
    }

    /// Starts the watcher, waits until events from the test's own setup have stopped arriving (FSEvents can deliver
    /// them late on a loaded machine), runs `action` and returns the first batch reported after it.
    func firstChange(_ watcher: RepoWatcher, log: EventLog, after action: () throws -> Void) async throws -> RepoWatcher.Changes? {
        watcher.start()
        defer { watcher.stop() }
        try await Task.sleep(for: .milliseconds(300))
        for _ in 0..<10 {
            let seen = log.count
            try await Task.sleep(for: .milliseconds(400))
            if log.count == seen { break }
        }
        let before = log.count
        try action()
        for _ in 0..<100 where log.count == before {
            try await Task.sleep(for: .milliseconds(50))
        }
        return log.item(at: before)
    }

    func makeWatcher(_ repos: [URL]) -> (RepoWatcher, EventLog) {
        let log = EventLog()
        let watcher = RepoWatcher(repos: repos, latency: 0.05) { log.append($0) }
        return (watcher, log)
    }

    @Test func reportsChangedRepo() async throws {
        let root = try TestGit.temporaryFolder("watch")
        let repoA = root.appending(path: "a")
        let repoB = root.appending(path: "b")
        try FileManager.default.createDirectory(at: repoA.appending(path: "src"), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: repoB, withIntermediateDirectories: true)

        let (watcher, log) = makeWatcher([repoA, repoB])
        let changed = try await firstChange(watcher, log: log) {
            try "x".write(to: repoA.appending(path: "src/f.txt"), atomically: true, encoding: .utf8)
        }
        #expect(changed?.repos.map(\.lastPathComponent) == ["a"])
        #expect(changed?.workingTree.map(\.lastPathComponent) == ["a"])
        #expect(changed?.paths[repoA] == ["src"])
    }

    @Test func separatesGitInternalChanges() async throws {
        let repo = try TestGit.temporaryFolder("watch")
        try FileManager.default.createDirectory(at: repo.appending(path: ".git/refs"), withIntermediateDirectories: true)

        let (watcher, log) = makeWatcher([repo])
        let changed = try await firstChange(watcher, log: log) {
            try "x".write(to: repo.appending(path: ".git/refs/HEAD2"), atomically: false, encoding: .utf8)
        }
        #expect(changed?.repos == [repo])
        #expect(changed?.workingTree.isEmpty == true)
    }

    /// A commit in a linked worktree only touches the main repository's `.git`: it is reported for the worktree.
    @Test func followsGitDirectoriesOutsideTheWorktree() async throws {
        let (main, _) = try await RepositoryTests.makeRepo()
        let worktree = main.url.deletingLastPathComponent().appending(path: "wt").resolvingSymlinksInPath()
        try await TestGit.runner.run(["worktree", "add", "-q", "-b", "PROJ-70", worktree.path], in: main.url)
        try await Task.sleep(for: .milliseconds(200))

        let (watcher, log) = makeWatcher([worktree])
        #expect(watcher.watchedPaths.count == 2)
        let changed = try await firstChange(watcher, log: log) {
            try "ref: refs/heads/other\n".write(
                to: main.url.appending(path: ".git/worktrees/wt/HEAD"), atomically: false, encoding: .utf8
            )
        }
        #expect(changed?.repos == [worktree])
        #expect(changed?.workingTree.isEmpty == true)
    }

    @Test func classifiesEvents() throws {
        let root = try TestGit.temporaryFolder("watch")
        let repoA = root.appending(path: "a")
        let repoB = root.appending(path: "b")
        let watcher = RepoWatcher(repos: [repoA, repoB]) { _ in }
        watcher.setIgnoredDirectories(["dist/", ".next"], for: repoA)
        let a = repoA.path
        let none = FSEventStreamEventFlags(kFSEventStreamEventFlagNone)

        var changes = watcher.simulate([
            (a + "/dist/assets/", none), (a + "/.next", none), (a + "/x/node_modules/y/", none),
            (a + "/.git/objects/ab/", none), (a + "/.git/logs/refs/", none), (root.path + "/elsewhere/", none),
        ])
        #expect(changes.repos.isEmpty)

        changes = watcher.simulate([(a + "/distribution/", none), (a + "/", none), (a + "/.git/", none)])
        #expect(changes.repos == [repoA] && changes.workingTree == [repoA])
        #expect(changes.paths[repoA] == ["distribution", ""])

        changes = watcher.simulate([(root.path + "/", FSEventStreamEventFlags(kFSEventStreamEventFlagMustScanSubDirs))])
        #expect(changes.rescan == [repoA, repoB])
        changes = watcher.simulate([("/", FSEventStreamEventFlags(kFSEventStreamEventFlagKernelDropped))])
        #expect(changes.rescan == [repoA, repoB] && changes.workingTree == [repoA, repoB])
    }
}
