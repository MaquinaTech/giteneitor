# Giteneitor

**A native, featherweight Git client for macOS, Windows and Linux, built for the age of coding agents.**

**Website:** [giteneitor.vercel.app](https://giteneitor.vercel.app) ([en español](https://giteneitor.vercel.app/es/))

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshot-dark.png">
  <img src="docs/screenshot-light.png" width="1240" alt="Giteneitor's main window: a sidebar of repositories grouped by folder (backend, frontend, platform), each with its branch, its number of changed files and its commits to pull or push; the web-app repository is open, with its staged and unstaged files on the left and the diff of a changed file on the right, its added and removed lines and changed words highlighted.">
</picture>

Coding agents now write much of the code. You start one agent in one repository, another in a second one, and a
third fixes a bug in a service you haven't opened in weeks. Your job changes: less typing,
more *watching, reviewing and shipping*. You need to see what changed in every repository, read the diffs, keep what's
good, commit it, push it and open the pull request, all without opening a 1.6 GB IDE for each one.

Giteneitor is that control tower: every repository on one screen, live, in a 16 MB app that uses about 40 MB of memory
and no CPU while it waits. No Electron and no web view: it is written in Rust.

- **All your repositories at a glance.** It finds every repository under the folders you choose, groups them by
  folder and shows each one's branch, changes and commits to pull or push. The list updates the moment an agent
  touches a file, with no polling.
- **Review what the agents did.** A fast native diff viewer, staging file by file, commit, push and "Create Pull
  Request" for GitHub, GitLab and Bitbucket.
- **Act on many repositories at once.** Fetch or pull a whole group, or switch every repository in it to the same
  branch, in one action.
- **Resolve conflicts without an IDE.** Pick mine, incoming or both for each conflict block, then complete the merge,
  rebase, cherry-pick or revert.
- **Your git, untouched.** It runs the `git` your terminal finds first, with
  your config, SSH keys, credential helper and hooks (husky, lint-staged…), so what the agents do in the terminal and
  what you see in the app are the same thing.

## Why a separate Git client, now

When agents do the editing, an editor is no longer the place where you spend the day. What remains is reviewing and
integrating changes across many repositories, and that is a Git workflow, not an IDE workflow.

| Measured on the same 11 repositories, on a Mac | Giteneitor 2.0 | Visual Studio Code 1.146 |
|---|---|---|
| Size on disk | **16 MB** | 1.6 GB |
| Processes | **1** | 9 |
| Memory (physical footprint) | **37 MB** | 746 MB |
| CPU while idle, over 60 s | **0.01 s** | 0.85 s |

How this was measured, so you can repeat it:

- **Machine:** Mac mini M2 with 24 GB, macOS 27.2.
- **Repositories:** 11 open-source repositories (mypy, pylint, sympy, sqlalchemy, networkx, xarray, sqlglot, tokio,
  ripgrep, nats-server and twenty), opened as one folder.
- **VS Code:** a fresh profile with no extensions, which is the best case. A real setup with extensions uses more. It was
  measured for Giteneitor 1.0, on the same machine and with earlier copies of the same repositories.
- **Method:** memory is macOS's physical footprint summed over every process of the app, read 30 s (Giteneitor) or
  60 s (VS Code) after launch. CPU is the CPU time the app's processes used during the following 60 s with no
  interaction.
- **Size** is the app built for one processor. The download for macOS has both, Apple silicon and Intel, and takes
  twice as much once installed.

Treat the numbers as indicative, not as a lab benchmark.

### Designed to live next to agents

- **It never fights an agent for the index.** Reads use `GIT_OPTIONAL_LOCKS=0`, so a refresh never takes
  `index.lock` while an agent is committing.
- **It stays quiet in the background.** File events only mark a repository as stale while the app is not in front.
  Refreshes happen when you look (or once a minute with the menu bar or tray icon on), and diffs reload only when
  the file you are viewing changes. File events inside ignored folders (`node_modules`, build output) and git's own
  object store are dropped without refreshing anything.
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
  builtin monitor is kept), external diff tools or `textconv` drivers. Reading never uses the network either.
- **Other programs need your permission.** If a repository's own configuration has content filters, as git-crypt sets
  up, git runs them just to read it. Giteneitor shows you the commands and doesn't read the repository until you press
  "Trust", and asks again if they change. Git LFS and the filters of your own configuration don't ask.
- **What you do yourself runs as in your terminal.** A commit runs the repository's hooks, and a fetch, a pull or a push
  its ssh command and credential helper. So does the automatic fetch, which is off by default: leave it off if you keep
  repositories that you don't trust in your folders.
- **You commit, push and discard what you see.** If an agent switches the branch, or changes the list of files or what is
  staged, just before your click, Giteneitor does nothing and tells you. A push only sends the branch on the screen.
- **Code can't hide.** Invisible characters, and those that change the order of the text, are shown by their code
  (`<U+202E>`) in diffs, conflicts and names.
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

### At home on every system

- One engine and one interface for the three systems, in Rust, drawn without the graphics card, which is what keeps its
  memory low. Light and dark appearance, as your system.
- Keyboard first, with a command palette (⌘K or Ctrl+K) for any repository, branch or action.
- Labels for screen readers, and a code font size you can change.
- English and Spanish; the app follows your system language.
- Optional icon in the menu bar or the system tray, with the repositories that have changes or commits to push or pull.
  With it, closing the window keeps the app running.

## Features

- **Sidebar:** repositories grouped by folder, with favorites. Search by repository or branch name. Right-click to
  fetch, pull, open in your editor, your terminal, the file manager or the repository's web page, or to hide a repository.
- **Changes:** each file has a checkbox: ✓ staged, ○ not staged, half circle partly staged. Click it, press Space or
  double-click. Right-click to discard, open or copy the path. If nothing is staged, the commit includes everything
  except nested repositories (a folder that is a git repository itself, such as an agent's clone), which are left out
  with a notice.
  A line above the message says exactly what will go in.
- **Diff:** a fast viewer that copies code without line numbers, with search (⌘F or Ctrl+F). Binary files, file mode changes
  and very large diffs (over 4 MB) get their own views instead of freezing the window.
- **Commit:** ↑ in the empty message field recalls recent messages. "Commit and Push" in one step.
- **Branches:** switch to any local or remote branch with fuzzy search (⌘B or Ctrl+B), or create one from the current branch
  or from the remote's default branch. The first push publishes the branch and offers "Create Pull Request". When a
  branch's remote copy is deleted (say, after its pull request was merged), it is marked as such: there is nothing to
  pull, and pushing publishes it again.
- **Merge:** "Merge Branch…" preselects the remote's default branch and fetches first.
- **Remotes:** the remote used for the default branch, the web page and a branch's first push is the branch's upstream
  remote, else `origin`, else the first one. SSH host aliases from `~/.ssh/config` (`git@github-work:org/repo`) open
  the right web page.
- **Conflicts:** resolve each conflict block (mine, incoming or both) or the whole file. "Mine" is always your work, also
  in a rebase, where git calls it "theirs". With git's `diff3` or `zdiff3`
  conflict style, the merge base is shown too.
  A banner tracks merges, rebases, cherry-picks, reverts and `git am`, with Continue and Abort.
- **Groups:** click the name of a group to see all its repositories, fetch or pull them, or switch them all to the same
  branch. Repositories without that branch are skipped, and a branch that only exists on the
  remote is created locally with tracking. With several root folders, groups start with the root folder's name
  (`Developer`, `GitHub/frontend`), so repositories of different roots never mix.
- **Automatic fetch** every 5, 15 or 30 minutes, only while the app is in front. Off by default.

## Install

You need git: on Windows, [Git for Windows](https://gitforwindows.org); on macOS, `xcode-select --install`; on Linux, your
distribution's package.

Download the file for your system from the [latest release](https://github.com/MaquinaTech/giteneitor/releases/latest):

| System | File |
|---|---|
| Windows 10 (1809) or later, 64-bit | `Giteneitor-…-windows-x64-setup.exe`. It installs for your user only and needs no administrator |
| macOS 15 or later, Apple silicon or Intel | `Giteneitor-….dmg`. Drag the app to Applications |
| Ubuntu 22.04, Debian 12 or later | `giteneitor_…_amd64.deb`. `sudo apt install ./giteneitor_…_amd64.deb` |
| Other Linux distributions (x86-64, glibc 2.35 or later) | `Giteneitor-….AppImage`. `chmod +x` it and open it |

The files are not signed with a paid certificate, so the system warns the first time:

- **Windows:** "Windows protected your PC" > More info > Run anyway.
- **macOS:** open it once, then System Settings > Privacy & Security > Open Anyway. Or remove the quarantine flag:
  `xattr -dr com.apple.quarantine /Applications/Giteneitor.app`.

To build it from source you need [Rust](https://rustup.rs) and, on Linux, `libfontconfig-dev`:

```sh
git clone https://github.com/MaquinaTech/giteneitor.git
cd giteneitor
cargo build --release     # leaves target/release/giteneitor
./scripts/install.sh      # only on macOS: builds the app and copies it to /Applications (or ~/Applications)
```

## Keyboard shortcuts

| Action | macOS | Windows and Linux |
|---|---|---|
| Command palette: repository, branch or action | ⌘K | Ctrl+K |
| Commit / Commit and Push | ⌘↩ / ⇧⌘↩ | Ctrl+Enter / Ctrl+Shift+Enter |
| Push / Pull / Fetch | ⇧⌘P / ⇧⌘L / ⌥⌘F | Ctrl+Shift+P / Ctrl+Shift+L / Ctrl+Alt+F |
| Switch branch / Merge branch | ⌘B / ⇧⌘M | Ctrl+B / Ctrl+Shift+M |
| Stage all | ⇧⌘A | Ctrl+Shift+A |
| Refresh | ⌘R | Ctrl+R |
| Find in the diff / next / previous | ⌘F / ⌘G / ⇧⌘G | Ctrl+F / Ctrl+G / Ctrl+Shift+G |
| Open in editor / terminal / file manager / web page | ⇧⌘E / ⇧⌘T / ⇧⌘R / ⇧⌘O | Ctrl+Shift+E / T / R / O |
| Code text size | ⌘+ (or ⌘=) / ⌘− / ⌘0 | Ctrl++ (or Ctrl+=) / Ctrl+− / Ctrl+0 |
| Settings | ⌘, | Ctrl+, |

## Settings

Open Settings with ⌘, or Ctrl+,. You can set:

- the folders that contain your repositories (searched 3 levels deep, each subfolder becomes a group and what is not in one goes under "Other"). On first
  launch these are whichever of `~/Developer`, `~/Projects`, `~/Code`, `~/Repos`, `~/source/repos`, `~/src`,
  `~/dev`, `~/Sites` and `~/GitHub` exist;
- hidden repositories;
- protected branches;
- the default branch to merge from;
- automatic fetch;
- the icon in the menu bar or the system tray;
- your editor and terminal apps. By default, the first editor installed of VS Code, Cursor, Zed, Windsurf, VSCodium,
  Sublime Text and a few more of each system, and the system's usual terminal.

| System | Settings | Cache |
|---|---|---|
| macOS | `~/Library/Application Support/Giteneitor` | `~/Library/Caches/Giteneitor` |
| Windows | `%APPDATA%\Giteneitor` | `%LOCALAPPDATA%\Giteneitor` |
| Linux | `~/.config/giteneitor` | `~/.cache/giteneitor` |

The cache is safe to delete. It holds the repository list, the last status and the non-secret part of your shell
environment: `PATH`, locale and toolchain folders, never tokens or keys. Uninstalling the app leaves both folders: delete
them if you don't want them.

## Troubleshooting

| Symptom | Fix |
|---|---|
| macOS says that Giteneitor "is damaged" or "can't be opened", or Windows that it "protected your PC" | The files are not signed with a paid certificate: see [Install](#install) |
| Windows: "Giteneitor is running" when updating | Quit it first (Ctrl+Q, or Quit in the icon of the system tray): it could be in the middle of a push |
| Linux: there is no icon in the tray | GNOME only shows them with an extension such as [AppIndicator](https://extensions.gnome.org/extension/615/appindicator-support/). With the preference on, closing the window minimizes it |
| No repositories appear | On first launch Giteneitor looks in the usual code folders (`~/Developer`, `~/Projects`, `~/Code`, `~/GitHub`…). If yours live elsewhere, click "Add Folder…" in the window or add them in Settings. See also [Not included (yet)](#not-included-yet) for what discovery skips |
| macOS asks for access to Documents, Desktop, iCloud Drive or an external disk | macOS protects those places: allow it once for repositories that live there. A rebuilt, ad-hoc-signed copy counts as a new app, so macOS may ask again after you update from source |
| Push or pull fail with an authentication error | The app never asks for passwords. Load your SSH key (`ssh-add -l`) or set up a credential helper, as for the terminal |
| The first push or pull to a new SSH host fails (the details say "Host key verification failed") | SSH asks to confirm an unknown host in a terminal, which the app can't show. Run `ssh -T git@github.com` (with your host) once in a terminal and accept the key |
| Push fails after 15 minutes saying git printed nothing | A `pre-push` hook ran that long without output, or the network stalled. Run `git push` in a terminal to see which |
| A hook fails with "node: command not found" | On macOS and Linux, make sure `$SHELL -ilc 'command -v node'` finds it (`$SHELL -ic` for csh and tcsh), then restart the app |
| Which `git` does the app use? | The first one on your login shell's `PATH`: `$SHELL -ilc 'command -v git'`. On Windows, the first one on your `PATH`, or the one of Git for Windows |

## Not included (yet)

Giteneitor is deliberately small. There is no history (log) view, stash, tags or blame yet.

Discovery searches 3 levels below each root folder. It skips hidden folders, symbolic links, packages, and folders
named `node_modules`, `Pods`, `DerivedData`, `build`, `dist`, `target` or `vendor` (a repository with one of those names is
still found). It never looks inside a repository, so a root folder that is itself a repository shows only itself.

## Development

```sh
cargo run -p giteneitor     # the app
cargo test                  # both crates: real temporary repositories, processes, the watcher and the window
cargo clippy --all-targets -- -D warnings && cargo fmt --check
```

The code is in two crates:

- **`crates/core` (giteneitor-core):** the git engine. It runs `git` as a child process that can be stopped with everything
  it started, parses porcelain v2 status, diffs, branches and conflicts, watches repositories and discovers them on disk.
  It has no interface code.
- **`crates/app`:** the app. The interface is in `ui/`, written in [Slint](https://slint.dev), and drawn by its software
  renderer.

The CI runs the tests on the three systems. [`packaging/`](packaging/README.md) says how the installers are built.

Environment variables for diagnostics:

| Variable | Effect |
|---|---|
| `GITENEITOR_ROOT=/path` | Use this folder of repositories and don't read or write your settings |
| `GITENEITOR_LANGUAGE=es` or `en` | Use this language instead of the system's |
| `GITENEITOR_APPEARANCE=light` or `dark` | Use this appearance instead of the system's |

Translations live in `crates/app/lang/<language>/LC_MESSAGES/giteneitor.po` (the app) and in `crates/core/src/i18n.rs`
(git errors).

Version 1, a macOS app written in Swift, is at the tag
[`v1.0.0`](https://github.com/MaquinaTech/giteneitor/tree/v1.0.0). Version 2 reads its settings.

## Contributing

Issues and pull requests are welcome. Please run the commands above before opening a pull request, and add a test for any
change to the git engine.

## License

[MIT](LICENSE) © 2026 Nicolás López de Lerma López. The interface uses [Slint](https://slint.dev) under its
[royalty-free license](https://github.com/slint-ui/slint/blob/master/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md).
