# Giteneitor

**A native, featherweight Git client for macOS, built for the age of coding agents.**

**Website:** [giteneitor.vercel.app](https://giteneitor.vercel.app) ([en español](https://giteneitor.vercel.app/es/))

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshot-dark.png">
  <img src="docs/screenshot-light.png" width="1240" alt="Giteneitor's main window: a sidebar of repositories grouped by folder (backend, frontend, platform), each with its branch, its number of changed files and its commits to pull or push; the web-app repository is open, with its staged and unstaged files on the left and the diff of a changed file on the right, its added and removed lines and changed words highlighted.">
</picture>

Coding agents now write much of the code. You start one agent in one repository, another in a second one, and a
third fixes a bug in a service you haven't opened in weeks. Your job changes: less typing,
more *watching, reviewing and shipping*. You need to see what changed in every repository, read the diffs, keep what's
good, commit it, push it and open the pull request, all without opening a 1.6 GB IDE for each one.

Giteneitor is that control tower: every repository on one screen, live, in a 6 MB app that uses about 40 MB of memory
and no CPU while it waits.

- **All your repositories at a glance.** It finds every repository under the folders you choose, groups them by
  folder and shows each one's branch, changes and commits to pull or push. The list updates the moment an agent
  touches a file, with no polling.
- **Review what the agents did.** A fast native diff viewer, staging file by file, commit, push and "Create Pull
  Request" for GitHub, GitLab and Bitbucket.
- **Act on many repositories at once.** Fetch or pull a whole group, or switch every repository in it to the same
  branch, in one action.
- **Resolve conflicts without an IDE.** Pick mine, theirs or both for each conflict block, then complete the merge,
  rebase, cherry-pick or revert.
- **Your git, untouched.** It runs the `git` your terminal finds first (Homebrew, MacPorts, Nix or Apple's), with
  your config, SSH keys, credential helper and hooks (husky, lint-staged…), so what the agents do in the terminal and
  what you see in the app are the same thing.

## Why a separate Git client, now

When agents do the editing, an editor is no longer the place where you spend the day. What remains is reviewing and
integrating changes across many repositories, and that is a Git workflow, not an IDE workflow.

| Measured on the same 11 repositories | Giteneitor 1.0 | Visual Studio Code 1.146 |
|---|---|---|
| Size on disk | **6.7 MB** | 1.6 GB |
| Processes | **1** | 9 |
| Memory (physical footprint) | **43 MB** | 746 MB |
| CPU while idle, over 60 s | **0 s** | 0.85 s |
| Window visible after launch | **0.8 s** | n/a |
| Status of all 11 repositories ready | **2.0 s** | n/a |

How this was measured, so you can repeat it:

- **Machine:** Mac mini M2 with 24 GB, macOS 27.2.
- **Repositories:** 11 open-source repositories, about 45,000 tracked files in total (mypy, pylint, sympy, sqlalchemy,
  networkx, xarray, sqlglot, tokio, ripgrep, nats-server and twenty), opened as one folder.
- **VS Code:** a fresh profile with no extensions, which is the best case. A real setup with extensions uses more.
- **Method:** memory is macOS's physical footprint summed over every process of the app, read 30 s (Giteneitor) or
  60 s (VS Code) after launch. CPU is the CPU time the app's processes used during the following 60 s with no
  interaction.
- **Launch times** are for a second launch, with `GITENEITOR_TRACE=1`. The first launch also reads your shell's
  environment and takes about a second longer.
- **Load:** another heavy workload was running on the machine during the measurements. Treat the numbers as
  indicative, not as a lab benchmark.

### Designed to live next to agents

- **It never fights an agent for the index.** Reads use `GIT_OPTIONAL_LOCKS=0`, so a refresh never takes
  `index.lock` while an agent is committing.
- **It stays quiet in the background.** File events only mark a repository as stale while the app is not in front.
  Refreshes happen when you look, and diffs reload only when the file you are viewing changes. File events inside
  ignored folders (`node_modules`, build output) and git's own object store are dropped without refreshing anything.
- **Hooks behave as in your terminal.** The app loads your login shell's environment once, so `node` from nvm,
  Homebrew tools and the rest are found by your hooks. If a hook fails, the error has a "Details" button with its full
  output.
- **It stays responsive.** Stopping a command (the ⓧ next to "Pushing…") or a timeout ends git and everything a
  hook started. A hung hook or a stuck network can't freeze the app. Fetch and pull stop after 120 s *without any
  output*, not after 120 s in total, so large transfers finish. Push allows 15 minutes without output, because a
  `pre-push` hook may run your tests quietly; the error then says that git printed nothing for that long.

### Safe by default

- **Refreshing never runs a repository's fsmonitor hook or diff drivers.** Repositories unzipped or copied from
  elsewhere can set commands in their own `.git/config`. Giteneitor never runs a `core.fsmonitor` hook command (git's
  builtin monitor is kept), external diff tools or `textconv` drivers. Content filters (`filter.*.clean`, as used by
  Git LFS) still run when git needs them, exactly as in your terminal.
- **No accidental conflict markers.** You can't commit or stage files that still contain `<<<<<<<` markers by
  accident: Commit is disabled while conflicts remain, and "Mark as Resolved" checks the file first.
- **File names are file names.** Paths are passed literally, so discarding `app/[id]/page.tsx` never touches
  `app/i/page.tsx`.
- **Protected branches** (`main` and `master` by default, wildcards such as `release/*` allowed) show a lock, and
  pushing to them, from any button, menu or shortcut, asks for confirmation first.
- **Your history stays yours.** Commit messages are kept as you write them; lines that start with `#` are not
  dropped.
- **Destructive actions ask first.** Discard, abort and "quit while git is running" ask for confirmation.
- **Private.** No accounts, no telemetry, no analytics. The only network traffic is the one your own `git` makes.

### A real Mac app

- Native SwiftUI for macOS 26 and later, with Liquid Glass where macOS uses it (toolbar, sidebar, floating panels),
  light and dark appearance.
- Keyboard first, with a command palette (⌘K) for any repository, branch or action.
- Full VoiceOver labels, and a code font size you can change (⌘+ or ⌘= / ⌘− / ⌘0).
- English and Spanish; the app follows your system language.
- Optional menu bar icon listing the repositories with changes or commits to push or pull.
- Zero third-party dependencies: about 8,800 lines of Swift, plus about 1,500 lines of tests.

## Features

- **Sidebar:** repositories grouped by folder, with favorites. Search by repository or branch name. Right-click to
  fetch, pull, open in your editor, Terminal, Finder or the repository's web page, or to hide a repository.
- **Changes:** each file has a checkbox: ✓ staged, ○ not staged, half circle partly staged. Click it, press Space or
  double-click. Right-click to discard, open or copy the path. If nothing is staged, the commit includes everything
  except nested repositories (a folder that is a git repository itself, such as an agent's clone), which are left out
  with a notice.
  A line above the message says exactly what will go in.
- **Diff:** a native viewer that copies code without line numbers, with ⌘F search. Binary files, file mode changes
  and very large diffs (over 4 MB) get their own views instead of freezing the window.
- **Commit:** ↑ in the empty message field recalls recent messages. "Commit and Push" in one step.
- **Branches:** switch to any local or remote branch with fuzzy search (⌘B), or create one from the current branch
  or from the remote's default branch. The first push publishes the branch and offers "Create Pull Request". When a
  branch's remote copy is deleted (say, after its pull request was merged), it is marked as such: there is nothing to
  pull, and pushing publishes it again.
- **Merge:** "Merge Branch…" (⇧⌘M) preselects the remote's default branch and fetches first.
- **Remotes:** the remote used for the default branch, the web page and a branch's first push is the branch's upstream
  remote, else `origin`, else the first one. SSH host aliases from `~/.ssh/config` (`git@github-work:org/repo`) open
  the right web page.
- **Conflicts:** resolve each conflict block (mine, theirs or both) or the whole file. With git's `diff3` or `zdiff3`
  conflict style, the merge base is shown too.
  A banner tracks merges, rebases, cherry-picks, reverts and `git am`, with Continue and Abort.
- **Groups:** the "Group Overview" row of each folder fetches or pulls every repository in the group and switches
  them all to the same branch. Repositories without that branch are skipped, and a branch that only exists on the
  remote is created locally with tracking. With several root folders, groups start with the root folder's name
  (`Developer`, `GitHub/frontend`), so repositories of different roots never mix.
- **Automatic fetch** every 5, 15 or 30 minutes, only while the app is in front. Off by default.

## Install

Requirements:

- macOS 26 or later.
- Apple silicon. Intel builds are untested.
- The Command Line Tools (`xcode-select --install`) with the macOS 26 SDK or later, for git and to build. Xcode is
  not required.

Build and install from source:

```sh
git clone https://github.com/MaquinaTech/giteneitor.git
cd giteneitor
./scripts/install.sh      # builds in release mode, signs ad hoc and copies to /Applications (or ~/Applications)
```

`./scripts/build-app.sh` builds without installing, into `dist/Giteneitor.app`.

Or download `Giteneitor.zip` from the [latest release](https://github.com/MaquinaTech/giteneitor/releases/latest),
unzip it and move `Giteneitor.app` to Applications. The app is signed ad hoc, not notarized, so macOS blocks a
downloaded copy the first time. Building from source avoids that. If you download it, remove the quarantine flag once:

```sh
xattr -dr com.apple.quarantine /Applications/Giteneitor.app
```

## Keyboard shortcuts

| Action | Shortcut |
|---|---|
| Command palette: repository, branch or action | ⌘K |
| Commit / Commit and Push | ⌘↩ / ⇧⌘↩ |
| Push / Pull / Fetch | ⇧⌘P / ⇧⌘L / ⌥⌘F |
| Switch branch | ⌘B |
| Merge branch | ⇧⌘M |
| Stage all | ⇧⌘A |
| Refresh | ⌘R |
| Open in editor / Terminal / Finder / web page | ⇧⌘E / ⇧⌘T / ⇧⌘R / ⇧⌘O |
| Code text size | ⌘+ (or ⌘=) / ⌘− / ⌘0 |
| Settings | ⌘, |

## Settings

Open Settings with ⌘,. You can set:

- the folders that contain your repositories (searched 3 levels deep, each subfolder becomes a group). On first
  launch these are whichever of `~/Developer`, `~/Projects`, `~/Code`, `~/Repos`, `~/src`, `~/dev`, `~/Sites` and
  `~/GitHub` exist;
- hidden repositories;
- protected branches;
- the default branch to merge from;
- automatic fetch;
- the menu bar icon;
- your editor and terminal apps (by default the first installed of VS Code, Cursor, Zed, Windsurf, VSCodium, VS Code Insiders, Sublime Text, Nova, BBEdit or Xcode, and Terminal).

Settings are stored in `~/Library/Application Support/Giteneitor/settings.json`. A launch cache lives in
`~/Library/Caches/Giteneitor/` and is safe to delete. It holds the repository list, the last status and the
non-secret part of your shell environment: `PATH`, locale and toolchain folders, never tokens or keys.

Uninstall:

```sh
rm -rf /Applications/Giteneitor.app ~/Applications/Giteneitor.app
rm -rf ~/Library/Application\ Support/Giteneitor ~/Library/Caches/Giteneitor
rm -rf ~/Library/Saved\ Application\ State/io.github.maquinatech.giteneitor.savedState
defaults delete io.github.maquinatech.giteneitor 2>/dev/null || true
```

## Troubleshooting

| Symptom | Fix |
|---|---|
| "Giteneitor is damaged" or "can't be opened" | Build from source, or run `xattr -dr com.apple.quarantine /Applications/Giteneitor.app` |
| No repositories appear | On first launch Giteneitor looks in the usual code folders (`~/Developer`, `~/Projects`, `~/Code`, `~/GitHub`…). If yours live elsewhere, click "Add Folder…" in the window or add them in Settings (⌘,). See also [Not included (yet)](#not-included-yet) for what discovery skips |
| macOS asks for access to Documents, Desktop, iCloud Drive or an external disk | macOS protects those places: allow it once for repositories that live there. A rebuilt, ad-hoc-signed copy counts as a new app, so macOS may ask again after you update from source |
| Push or pull fail with an authentication error | The app never asks for passwords. Load your SSH key (`ssh-add -l`) or set up a credential helper, as for the terminal |
| The first push or pull to a new SSH host fails (the details say "Host key verification failed") | SSH asks to confirm an unknown host in a terminal, which the app can't show. Run `ssh -T git@github.com` (with your host) once in Terminal and accept the key |
| Push fails after 15 minutes saying git printed nothing | A `pre-push` hook ran that long without output, or the network stalled. Run `git push` in Terminal to see which |
| A hook fails with "node: command not found" | Make sure `$SHELL -ilc 'command -v node'` finds it (`$SHELL -ic` for csh and tcsh), then restart the app |
| Which `git` does the app use? | The first one on your login shell's `PATH`: `$SHELL -ilc 'command -v git'`. If that prints `/usr/bin/git`, it is Apple's from the Command Line Tools. `GITENEITOR_TRACE=1` also prints it at launch |

## Not included (yet)

Giteneitor is deliberately small. There is no history (log) view, stash, tags or blame yet.

Discovery searches 3 levels below each root folder. It skips hidden folders, symbolic links, packages, and folders
named `node_modules`, `Pods`, `DerivedData`, `build`, `dist` or `vendor` (a repository with one of those names is
still found). It never looks inside a repository, so a root folder that is itself a repository shows only itself.

## Development

```sh
./scripts/test.sh      # Core tests: parsers, real temporary repositories, processes, watcher
./scripts/check.sh     # tests plus a full app build (what CI runs)
```

The code is in two Swift packages:

- **`Core/` (GiteneitorCore):** the git engine. It runs `git` as a child process in its own process group, parses
  porcelain v2 status, diffs, branches and conflicts, watches repositories with FSEvents and discovers them on
  disk. It has no UI code and is fully tested against real temporary repositories.
- **`App/`:** the SwiftUI app, with Swift 6 strict concurrency and main-actor default isolation.

Diagnostic environment variables:

| Variable | Effect |
|---|---|
| `GITENEITOR_ROOT=/path` | Use this folder of repositories and don't read or write your settings |
| `GITENEITOR_TRACE=1` | Print launch timings, and the `git` in use, to stderr |
| `GITENEITOR_SNAPSHOT=/path` with `GITENEITOR_SNAPSHOT_STEPS=…` | Save PNG captures of the app's windows as they are on screen, Liquid Glass, sheets and popovers included, without screen recording permission (a process may capture its own windows). The steps are documented in `App/Sources/Giteneitor/Support/DebugSnapshot.swift`. Release builds only have the steps that look (select, open a sheet, resize); the ones that change repositories or settings (stage, commit, push…) exist only in debug builds (`swift build --package-path App`), which also draw the window as active when macOS keeps the app in the background, for example with the screen locked |
| `GITENEITOR_APPEARANCE=light` or `dark` | With `GITENEITOR_SNAPSHOT`: capture in that appearance. `-AppleLanguages '(es)'` after the executable picks the language |

Build variables, read by the scripts:

| Variable | Effect |
|---|---|
| `GITENEITOR_SDK=/path/to/MacOSX.sdk` | Build with this SDK instead of the default one (any macOS 26 or later SDK) |
| `GITENEITOR_JOBS=2` | Fewer parallel compile jobs, for a busy machine |

Translations live in `App/Resources/<language>.lproj` (app) and `Core/Sources/GiteneitorCore/Resources` (git
errors). Adding a language means adding one folder to each and listing it under `CFBundleLocalizations` in
`App/Resources/Info.plist`.

The build uses the default SDK of the selected developer tools, the newest one, and the app still runs on macOS 26
(`Package.swift` sets the minimum). `scripts/sdk.sh` says what to install when the Command Line Tools or a macOS 26 or
later SDK are missing. In the macOS 27 SDK `@State` is a macro whose compiler plugin ships only with Xcode, so the app
writes `@ViewLocalState`, a type alias of SwiftUI's `State` that is never treated as a macro, and builds with only the
Command Line Tools. Use it instead of `@State` in new views.

Code that needs the macOS 27 SDK goes inside `#if canImport(SwiftUI, _version: 8.0)` (SwiftUI's version in that SDK)
and `if #available(macOS 27, *)`, with a macOS 26 fallback: CI builds with both Xcode 26 (macOS 26 SDK) and Xcode 27.

## Contributing

Issues and pull requests are welcome. Please run `./scripts/check.sh` before opening a pull request, and add a test
in `Core/Tests` for any change to the git engine.

## License

[MIT](LICENSE) © 2026 Nicolás López de Lerma López
