import Foundation
import Testing
@testable import GiteneitorCore

@Suite struct StatusParserTests {
    @Test func parsesHeadersAndAllEntryTypes() {
        let records = [
            "# branch.oid 1234567890abcdef",
            "# branch.head PROJ-898",
            "# branch.upstream origin/PROJ-898",
            "# branch.ab +2 -1",
            "1 .M N... 100644 100644 100644 aaa bbb src/form/validator.ts",
            "1 A. N... 000000 100644 100644 000 ccc src/folder with spaces/índice.ts",
            "2 R. N... 100644 100644 100644 ddd eee R100 src/new.ts",
            "src/old.ts",
            "u UU N... 100644 100644 100644 100644 f1 f2 f3 package.json",
            "? notes.md",
        ]
        let data = Data(records.joined(separator: "\0").utf8 + [0])
        let status = StatusParser.parse(data)

        #expect(status.head == HeadState(
            branch: "PROJ-898", commit: "1234567890abcdef", upstream: "origin/PROJ-898", ahead: 2, behind: 1
        ))
        #expect(status.changes == [
            FileChange(path: "src/form/validator.ts", staged: nil, unstaged: .modified),
            FileChange(path: "src/folder with spaces/índice.ts", staged: .added, unstaged: nil),
            FileChange(path: "src/new.ts", originalPath: "src/old.ts", staged: .renamed, unstaged: nil),
            FileChange(path: "package.json", staged: .conflicted, unstaged: .conflicted, conflict: .bothModified),
            FileChange(path: "notes.md", staged: nil, unstaged: .untracked),
        ])
        #expect(status.staged.map(\.path) == ["src/folder with spaces/índice.ts", "src/new.ts"])
        #expect(status.unstaged.map(\.path) == ["src/form/validator.ts", "notes.md"])
        #expect(status.conflicted.map(\.path) == ["package.json"])
    }

    @Test func parsesDetachedAndInitialHead() {
        let data = Data("# branch.oid (initial)\0# branch.head (detached)\0".utf8)
        let status = StatusParser.parse(data)
        #expect(status.head.commit == nil)
        #expect(status.head.isDetached)
        #expect(status.isClean)
    }

    @Test(arguments: [
        ("DD", ConflictKind.bothDeleted, false, false), ("AU", .addedByUs, true, false),
        ("UD", .deletedByThem, true, false), ("UA", .addedByThem, false, true),
        ("DU", .deletedByUs, false, true), ("AA", .bothAdded, true, true), ("UU", .bothModified, true, true),
    ])
    func keepsConflictKinds(code: String, kind: ConflictKind, ours: Bool, theirs: Bool) throws {
        let data = Data("u \(code) N... 100644 100644 100644 100644 a b c f.txt\0".utf8)
        let change = try #require(StatusParser.parse(data).changes.first)
        #expect(change.conflict == kind && change.isConflicted)
        #expect(kind.oursExists == ours && kind.theirsExists == theirs)
    }

    @Test func handlesNewlinesAndNestedRepositories() {
        let data = Data("1 .M N... 100644 100644 100644 a b line\nbreak.txt\0? nested/\0".utf8)
        let changes = StatusParser.parse(data).changes
        #expect(changes.map(\.path) == ["line\nbreak.txt", "nested/"])
        #expect(changes[1].isDirectory && changes[1].isUntracked && !changes[0].isDirectory)
    }

    /// `branch.upstream` without `branch.ab`: the remote branch was deleted.
    @Test func detectsAGoneUpstream() {
        let gone = StatusParser.parse(Data("# branch.oid abc\0# branch.head PROJ-1\0# branch.upstream origin/PROJ-1\0".utf8))
        #expect(gone.head.upstream == "origin/PROJ-1" && gone.head.upstreamGone)
        let present = StatusParser.parse(Data("# branch.head PROJ-1\0# branch.upstream origin/PROJ-1\0# branch.ab +0 -0\0".utf8))
        #expect(!present.head.upstreamGone)
        #expect(!StatusParser.parse(Data("# branch.head PROJ-1\0".utf8)).head.upstreamGone)
    }

    @Test func decodesCacheWrittenBeforeConflictKinds() throws {
        let json = #"{"head":{"ahead":0,"behind":0},"changes":[{"path":"a","staged":{"modified":{}}}]}"#
        let status = try JSONDecoder().decode(RepoStatus.self, from: Data(json.utf8))
        #expect(status.changes.first?.conflict == nil && status.staged.count == 1)
    }
}

@Suite struct BranchParserTests {
    @Test func parsesLocalAndRemoteBranches() {
        let lines = [
            ["refs/heads/PROJ-898", "PROJ-898", "abc1234", "origin/PROJ-898", "ahead 2, behind 1", "*", "1760000000", "fix: PROJ-898 something"],
            ["refs/heads/old", "old", "def5678", "origin/old", "gone", " ", "1750000000", "feat: x"],
            ["refs/remotes/origin/HEAD", "origin", "abc1234", "", "", " ", "1760000000", ""],
            ["refs/remotes/origin/main", "origin/main", "999aaaa", "", "", " ", "1760000001", "Merge"],
        ]
        let output = lines.map { $0.joined(separator: "\0") }.joined(separator: "\n") + "\n"
        let branches = BranchParser.parse(output)

        #expect(branches.map(\.name) == ["PROJ-898", "old", "origin/main"])
        let current = branches[0]
        #expect(current.isCurrent && current.ahead == 2 && current.behind == 1 && !current.isRemote)
        #expect(current.subject == "fix: PROJ-898 something")
        #expect(branches[1].upstreamGone)
        let remote = branches[2]
        #expect(remote.isRemote && remote.remote == "origin" && remote.localName == "main")
        #expect(ProtectedBranches().contains(remote))
        #expect(ProtectedBranches().contains("master"))
        #expect(!ProtectedBranches().contains(current))
    }

    /// A subject ending in "\r" must not merge its record with the next one ("\r\n" is one `Character`).
    @Test func subjectsEndingInCarriageReturn() {
        let lines = [
            ["refs/heads/a", "a", "abc1234", "", "", "*", "1760000000", "windows subject\r"],
            ["refs/heads/b", "b", "def5678", "", "", " ", "1750000000", "next"],
        ]
        let branches = BranchParser.parse(lines.map { $0.joined(separator: "\0") }.joined(separator: "\n") + "\n")
        #expect(branches.map(\.name) == ["a", "b"])
        #expect(branches.first?.subject == "windows subject")
    }

    @Test func formatUsesNulSeparators() {
        #expect(BranchParser.format.contains("%00"))
    }
}

@Suite struct DiffParserTests {
    @Test func parsesHunksWithLineNumbers() {
        let diff = """
        diff --git a/src/a.ts b/src/a.ts
        index 111..222 100644
        --- a/src/a.ts
        +++ b/src/a.ts
        @@ -10,4 +10,5 @@ function main() {
         const a = 1
        -const x = validate(input)
        +const x = validate(input, rules)
        +const y = 2
         return x
        \\ No newline at end of file
        @@ -40 +41 @@
        -old
        +new

        """
        let files = DiffParser.parse(diff)
        #expect(files.count == 1)
        let file = files[0]
        #expect(file.path == "src/a.ts")
        #expect(file.hunks.count == 2)
        #expect(file.additions == 3 && file.deletions == 2)

        let lines = file.hunks[0].lines
        #expect(lines.map(\.kind) == [.context, .removed, .added, .added, .context, .noNewline])
        #expect(lines[5].text == "\\ No newline at end of file")
        #expect(lines[0].oldNumber == 10 && lines[0].newNumber == 10)
        #expect(lines[1].oldNumber == 11 && lines[1].newNumber == nil)
        #expect(lines[3].newNumber == 12)
        #expect(lines[4].oldNumber == 12 && lines[4].newNumber == 13)

        let second = file.hunks[1]
        #expect(second.oldStart == 40 && second.oldCount == 1 && second.newStart == 41)
    }

    @Test func parsesNewAndBinaryFiles() {
        let diff = """
        diff --git a/new.txt b/new.txt
        new file mode 100644
        --- /dev/null
        +++ b/new.txt
        @@ -0,0 +1 @@
        +hello
        diff --git a/logo.png b/logo.png
        Binary files a/logo.png and b/logo.png differ
        """
        let files = DiffParser.parse(diff)
        #expect(files.count == 2)
        #expect(files[0].oldPath == nil && files[0].newPath == "new.txt" && files[0].additions == 1)
        #expect(files[0].newMode == "100644")
        #expect(files[1].isBinary && files[1].hunks.isEmpty)
        // Binary diffs have no ---/+++ lines: the path comes from the header.
        #expect(files[1].path == "logo.png")
    }

    /// `diff.suppressBlankEmpty` writes blank context lines as empty lines.
    @Test func blankContextLinesKeepNumbering() {
        let diff = "diff --git a/e b/e\n--- a/e\n+++ b/e\n@@ -1,4 +1,4 @@\n l1\n\n l3\n-l4\n+X\n"
        let lines = DiffParser.parse(diff)[0].hunks[0].lines
        #expect(lines.map(\.kind) == [.context, .context, .context, .removed, .added])
        #expect(lines[2].oldNumber == 3 && lines[2].newNumber == 3)
        #expect(lines[3].oldNumber == 4 && lines[4].newNumber == 4)
    }

    @Test func linesThatLookLikeHeadersInsideHunks() {
        let diff = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n--- a\n-+++ b\n+++ c\n+@@ d\n"
        let lines = DiffParser.parse(diff)[0].hunks[0].lines
        #expect(lines.map(\.kind) == [.removed, .removed, .added, .added])
        #expect(lines.map(\.text) == ["-- a", "+++ b", "++ c", "@@ d"])
    }

    @Test func noNewlineMarkerInTheMiddle() {
        let diff = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1,2 @@\n-a\n\\ No newline at end of file\n+a\n+b\n"
        let lines = DiffParser.parse(diff)[0].hunks[0].lines
        #expect(lines.map(\.kind) == [.removed, .noNewline, .added, .added])
    }

    @Test func decodesQuotedPaths() {
        let diff = "diff --git \"a/\\303\\255ndice \\\"q\\\".txt\" \"b/\\303\\255ndice \\\"q\\\".txt\"\n"
            + "--- \"a/\\303\\255ndice \\\"q\\\".txt\"\t\n+++ \"b/\\303\\255ndice \\\"q\\\".txt\"\t\n@@ -1 +1 @@\n-1\n+2\n"
        let file = DiffParser.parse(diff)[0]
        #expect(file.oldPath == "índice \"q\".txt" && file.newPath == "índice \"q\".txt")
        #expect(DiffParser.unquoted("\"tab\\there\\\\\"") == "tab\there\\")
    }

    @Test func pathsWithSpacesAndTrailingTab() {
        let diff = "diff --git a/sp ace.txt b/sp ace.txt\nold mode 100644\nnew mode 100755\n"
            + "diff --git a/x y.bin b/x y.bin\nBinary files a/x y.bin and b/x y.bin differ\n"
            + "diff --git a/sp ace.txt b/sp ace.txt\n--- a/sp ace.txt\t\n+++ b/sp ace.txt\t\n@@ -1 +1 @@\n-1\n+2\n"
        let files = DiffParser.parse(diff)
        #expect(files.map(\.path) == ["sp ace.txt", "x y.bin", "sp ace.txt"])
        #expect(files[0].isModeChangeOnly && files[0].oldMode == "100644" && files[0].newMode == "100755")
        #expect(DiffParser.headerPaths("a/old name b/new name").1 == "new name")
    }

    @Test func renamesAndCopies() {
        let diff = "diff --git a/a.txt b/b.txt\nsimilarity index 100%\nrename from a.txt\nrename to b.txt\n"
            + "diff --git a/c.txt \"b/d\\tx.txt\"\ncopy from c.txt\ncopy to \"d\\tx.txt\"\n"
        let files = DiffParser.parse(diff)
        #expect(files[0].oldPath == "a.txt" && files[0].newPath == "b.txt")
        #expect(files[1].oldPath == "c.txt" && files[1].newPath == "d\tx.txt")
    }

    @Test func skipsCombinedDiffs() {
        let diff = "diff --cc f\nindex 1,2..0\n--- a/f\n+++ b/f\n@@@ -1,1 -1,1 +1,5 @@@\n++<<<<<<< HEAD\n"
            + "diff --git a/g b/g\n--- a/g\n+++ b/g\n@@ -1 +1 @@\n-1\n+2\n"
        let files = DiffParser.parse(diff)
        #expect(files.map(\.path) == ["g"])
    }
}

@Suite struct GitErrorTests {
    @Test(arguments: [
        (" ! [remote rejected] devel -> devel (pre-receive hook declined)", GitError.Kind.pushRejectedByServer),
        (" ! [rejected]        feat -> feat (fetch first)", .pushNeedsPull),
        ("git@bitbucket.org: Permission denied (publickey).\nfatal: Could not read from remote repository.", .authentication),
        ("ssh: Could not resolve hostname bitbucket.org", .network),
        ("error: Your local changes to the following files would be overwritten by checkout:", .localChangesWouldBeOverwritten),
        ("hint: You have divergent branches and need to specify how to reconcile them.", .divergentBranches),
        ("nothing to commit, working tree clean", .nothingToCommit),
        ("fatal: something odd", .other),
        // Names echoed in messages do not decide the kind.
        ("fatal: invalid reference: fix-conflict-handling", .other),
        ("error: pathspec 'lint-staged-upgrade' did not match any file(s) known to git", .other),
        (" ! [rejected]        v1 -> v1 (would clobber existing tag)", .other),
        // pull.ff=only
        ("hint: Diverging branches can't be fast-forwarded, you need to either:\nfatal: Not possible to fast-forward, aborting.", .divergentBranches),
        ("ERROR: Repository not found.\nfatal: Could not read from remote repository.", .remoteRepositoryNotFound),
        ("remote: Repository not found.\nfatal: repository 'https://github.com/a/b.git/' not found", .remoteRepositoryNotFound),
        ("remote: Permission to a/b.git denied to someone.\nfatal: unable to access 'https://github.com/a/b.git/': The requested URL returned error: 403", .authentication),
        ("fatal: unable to access 'https://x.invalid/a.git/': Could not resolve host: x.invalid", .network),
        ("CONFLICT (content): Merge conflict in a.txt\nAutomatic merge failed; fix conflicts and then commit the result.", .conflicts),
        ("error: could not apply 1234567... msg\nhint: Resolve all conflicts manually, mark them as resolved with", .conflicts),
        ("error: You have not concluded your merge (MERGE_HEAD exists).", .operationInProgress),
        ("✖ lint-staged failed due to a git error.", .hookFailed),
    ])
    func classifiesErrors(stderr: String, kind: GitError.Kind) {
        #expect(GitError.classify(stderr) == kind)
    }

    @Test func detailsDropProgress() {
        let error = GitError(arguments: ["fetch"], exitCode: 1, stderr:
            "Receiving objects:  10% (1/10)\rReceiving objects: 100% (10/10), done.\nremote: Counting objects: 5, done.\nfatal: the real error\n")
        #expect(error.details == "fatal: the real error")
    }

    @Test func messagesAreLocalized() throws {
        let error = GitError(arguments: ["merge"], exitCode: 1, stderr: "Automatic merge failed")
        #expect(error.errorDescription?.isEmpty == false)
        let english = try #require(strings("en"), "no en strings in \(Bundle.core.bundlePath)")
        let spanish = try #require(strings("es"))
        #expect(english.count >= 16)
        #expect(Set(english.keys) == Set(spanish.keys))
        #expect(spanish["There are conflicts to resolve."] == "Hay conflictos que resolver.")
        #expect(spanish["git %@ failed (code %lld)."] == "git %@ falló (código %lld).")
        // Every key is a message the code uses, and the English text is the key itself.
        for (key, value) in english { #expect(key == value) }
        let fallback = GitError(arguments: ["frob"], exitCode: 2, stderr: "")
        #expect([english, spanish].contains { $0.values.contains(fallback.errorDescription?
            .replacingOccurrences(of: "frob", with: "%@").replacingOccurrences(of: "2", with: "%lld") ?? "") })
    }

    private func strings(_ language: String) -> [String: String]? {
        guard let path = Bundle.core.path(forResource: "Localizable", ofType: "strings", inDirectory: nil, forLocalization: language)
        else { return nil }
        return NSDictionary(contentsOfFile: path) as? [String: String]
    }
}

@Suite struct WebURLTests {
    @Test(arguments: [
        ("git@bitbucket.org:acme/widgets.git", "https://bitbucket.org/acme/widgets"),
        ("ssh://git@bitbucket.org/acme/widgets.git", "https://bitbucket.org/acme/widgets"),
        ("https://user@bitbucket.org/acme/widgets.git", "https://bitbucket.org/acme/widgets"),
        ("https://user:s3cret@github.com/a/b.git", "https://github.com/a/b"),
        ("http://user:s3cret@git.example.com:8080/a/b.git", "http://git.example.com:8080/a/b"),
        ("ssh://git@git.example.com:7999/proj/repo.git", "https://git.example.com/proj/repo"),
        ("org-123@github.com:a/b.git", "https://github.com/a/b"),
        ("github.com:a/b", "https://github.com/a/b"),
        ("https://github.com/a/b/", "https://github.com/a/b"),
    ])
    func convertsRemotes(remote: String, expected: String) {
        #expect(Repository.webURL(fromRemote: remote)?.absoluteString == expected)
    }

    @Test(arguments: ["/srv/repos/a.git", "./relative/path", "../x:y", "file:///srv/a.git", "https://host",
                      "git@ssh.dev.azure.com:v3/org/repo"])
    func ignoresNonWebRemotes(remote: String) {
        #expect(Repository.webURL(fromRemote: remote) == nil)
    }

    /// SSH host aliases resolve through `~/.ssh/config` (injected here), and SSH-only endpoints map to the web host.
    @Test(arguments: [
        ("git@github-work:org/repo.git", "https://github.com/org/repo"),
        ("ssh://git@github-work/org/repo.git", "https://github.com/org/repo"),
        ("git@unknown-alias:org/repo.git", "https://unknown-alias/org/repo"),
        ("ssh://git@ssh.github.com:443/org/repo.git", "https://github.com/org/repo"),
        ("ssh://git@altssh.gitlab.com:443/group/sub/repo.git", "https://gitlab.com/group/sub/repo"),
        ("ssh://git@altssh.bitbucket.org:443/team/repo.git", "https://bitbucket.org/team/repo"),
        ("git@ssh.dev.azure.com:v3/org/project/repo", "https://dev.azure.com/org/project/_git/repo"),
        ("https://github-work/org/repo.git", "https://github-work/org/repo"),
    ])
    func resolvesSSHHosts(remote: String, expected: String) {
        let aliases = ["github-work": "github.com"]
        #expect(Repository.webURL(fromRemote: remote) { aliases[$0] }?.absoluteString == expected)
    }

    @Test func sshHostOfRemotes() {
        #expect(Repository.sshHost(ofRemote: "git@github-work:org/repo.git") == "github-work")
        #expect(Repository.sshHost(ofRemote: "ssh://git@host:22/a/b") == "host")
        #expect(Repository.sshHost(ofRemote: "https://github.com/a/b") == nil)
        #expect(Repository.sshHost(ofRemote: "/srv/a.git") == nil)
    }

    @Test func readsTheHostNameFromSSHConfig() {
        let output = "user git\nhostname github.com\nport 22\nhostkeyalias none\n"
        #expect(SSHHostResolver.hostName(fromConfig: output) == "github.com")
        #expect(SSHHostResolver.hostName(fromConfig: "user git\n") == nil)
        #expect(SSHHostResolver.isPlainHost("github-work") && SSHHostResolver.isPlainHost("git.example.com"))
        #expect(!SSHHostResolver.isPlainHost("-oProxyCommand=x") && !SSHHostResolver.isPlainHost("a b"))
    }

    /// The real `ssh -G` reads the configuration without connecting.
    @Test func resolvesWithTheRealSSH() async {
        let resolver = SSHHostResolver()
        #expect(await resolver.hostName(for: "github.com", environment: ProcessInfo.processInfo.environment) == "github.com")
        #expect(await resolver.hostName(for: "-oProxyCommand=false", environment: [:]) == nil)
    }
}
