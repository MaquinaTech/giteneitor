# Giteneitor

**A native, featherweight Git client for macOS, Windows and Linux, built for the age of coding agents.**

**Website:** [giteneitor.vercel.app](https://giteneitor.vercel.app) ([en español](https://giteneitor.vercel.app/es/))

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshot-dark.png">
  <img src="docs/screenshot-light.png" width="1240" alt="Giteneitor's main window: a sidebar with the repositories and, at the top, the two worktrees whose agents need the user, one asking for a permission and one that has finished; the finished one is open, with every file that its branch changes on the left, and on the right the diff of one of them and the comments for the agent, each one with its state.">
</picture>

Coding agents now write much of the code. You start one agent in one repository, another in a second one, and a
third fixes a bug in a service you haven't opened in weeks. Your job changes: less typing,
more *watching, reviewing and shipping*. You need to see what changed in every repository, read the diffs, keep what's
good, commit it, push it and open the pull request, all without opening a 1.6 GB IDE for each one.

Giteneitor is that control tower: every repository on one screen, live, in a 19 MB app that uses about 40 MB of memory
and no CPU while it waits. No Electron and no web view: it is written in Rust.

- **All your repositories at a glance.** It finds every repository under the folders you choose, groups them by
  folder and shows each one's branch, changes and commits to pull or push. The list updates the moment an agent
  touches a file, with no polling.
- **Know whose turn it is.** Connect Claude Code or Codex and the list says which agent is working, which one has
  finished and which one waits for a permission. What needs you goes on top, under "Your Turn".
- **A worktree for each agent.** Worktrees are listed under their repository, wherever the agent created them. Create one
  with its branch in two clicks, and get a warning when two of them change the same file.
- **Review what the agents did.** The whole branch against the one it started from, committed or not. Mark each file as
  reviewed: when the agent changes it again, you see only what is new.
- **Answer on the code.** Comment on lines and send the comments to the agent, which goes on with them and tells you what
  it did with each one. For any other agent, copy them as a prompt.
- **Ship it.** Stage files or blocks, commit, push and "Create Pull Request" for GitHub, GitLab and Bitbucket. On GitHub,
  the state of the pull request and of its checks is next to the branch.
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

| Measured on the same 11 repositories, on a Mac | Giteneitor 2 | Visual Studio Code 1.146 |
|---|---|---|
| Size on disk | **19 MB** | 1.6 GB |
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
- **Size** is version 2.1.0 of the app built for one processor. The download for macOS has both, Apple silicon and
  Intel, and takes twice as much once installed. Memory and CPU were measured with version 2.0.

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
  up, or some of the hooks that git 2.54 allows there, git runs them just to read it. Giteneitor shows you the commands
  and doesn't read the repository until you press "Trust", and asks again if they change. Git LFS and the filters of your
  own configuration don't ask.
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
- **Destructive actions ask first, and can be undone.** Before discarding, aborting or deleting a worktree, your
  uncommitted files are saved in a restore point. The last 20 of each repository are kept in private refs
  (`refs/giteneitor/`) that a normal push doesn't send. Files over 100 MB are not saved, and the question says so.
- **It asks before touching your agent's settings.** "Connect" shows exactly what it adds, keeps a copy of the file and
  writes only if you accept. "Disconnect" takes it out. Nothing is connected by default.
- **Private.** No accounts, no telemetry, no analytics. Comments and the state of your agents stay in files on your
  computer. Besides what your own `git` does, the app asks GitHub for two things, and you can turn off both in Settings: once a day,
  the public list of versions of Giteneitor, to tell you when there is a new one; and the state of the pull request of
  the open branch, through GitHub's own program (`gh`) and only if you have it and are signed in.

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
- **Whole branch:** "Whole Branch" above the list, or "Review the Whole Branch" (⇧⌘B or Ctrl+Shift+B), shows everything
  that the branch changes against the branch in Settings, the remote's default one, or `main`. Space marks a file as
  reviewed and goes on to the next. The marks belong to the branch, so they are still there tomorrow.
- **Comments:** click or drag over the line numbers, or press C, to comment on them. "Send to the Agent" gives the
  comments to a connected agent: a Claude Code session that is waiting in a terminal goes on at once, one that is working gets them
  when it finishes, and Codex gets them when it finishes or with your next message. The agent answers each one through a
  small MCP server that is part of the app (`giteneitor mcp`).
- **Blocks:** "Stage Block", "Unstage Block" and "Discard Block…" on the first line of each block of a modified file.
- **Worktrees:** "New Worktree…" creates `<repository>.worktrees/<branch>` next to the repository, with a new branch or an
  existing one. "Delete Worktree…" saves first what is not committed, refuses while a connected agent works there or if
  there is something that it cannot save (submodules, commits in no branch), and never deletes a branch with commits that
  are not merged.
- **Restore points:** "Restore Points…" lists them and saves one when you want. "Undo" right after discarding does the
  same. They have the files as they were on the disk, not what was staged, and with the line ends that git gives them.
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
| Review the whole branch / New worktree | ⇧⌘B / ⇧⌘N | Ctrl+Shift+B / Ctrl+Shift+N |
| Mark as reviewed (in the list) / Comment (in the diff) | Space / C | Space / C |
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
- the coding agents that are connected;
- the notice of new versions and the state of pull requests, both on by default;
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
environment: `PATH`, locale and toolchain folders, never tokens or keys. The comments and the state of the agents are in
the folder `agents` of the settings. Disconnect the agents in Settings before you uninstall the app. Uninstalling the app leaves both folders: delete
them if you don't want them.

## Troubleshooting

| Symptom | Fix |
|---|---|
| macOS says that Giteneitor "is damaged" or "can't be opened", or Windows that it "protected your PC" | The files are not signed with a paid certificate: see [Install](#install) |
| Windows: "Giteneitor is running" when updating | Quit it first (Ctrl+Q, or Quit in the icon of the system tray): it could be in the middle of a push |
| Linux: there is no icon in the tray | GNOME only shows them with an extension such as [AppIndicator](https://extensions.gnome.org/extension/615/appindicator-support/). With the preference on, closing the window minimizes it |
| An agent is connected but nothing appears | Restart the sessions that were open. In Codex, type `/hooks` once and trust the new hooks. The agent has to work inside a repository of the list |
| No repositories appear | On first launch Giteneitor looks in the usual code folders (`~/Developer`, `~/Projects`, `~/Code`, `~/GitHub`…). If yours live elsewhere, click "Add Folder…" in the window or add them in Settings. See also [Not included (yet)](#not-included-yet) for what discovery skips |
| macOS asks for access to Documents, Desktop, iCloud Drive or an external disk | macOS protects those places: allow it once for repositories that live there. A rebuilt, ad-hoc-signed copy counts as a new app, so macOS may ask again after you update from source |
| Push or pull fail with an authentication error | The app never asks for passwords. Load your SSH key (`ssh-add -l`) or set up a credential helper, as for the terminal |
| The first push or pull to a new SSH host fails (the details say "Host key verification failed") | SSH asks to confirm an unknown host in a terminal, which the app can't show. Run `ssh -T git@github.com` (with your host) once in a terminal and accept the key |
| Push fails after 15 minutes saying git printed nothing | A `pre-push` hook ran that long without output, or the network stalled. Run `git push` in a terminal to see which |
| A hook fails with "node: command not found" | On macOS and Linux, make sure `$SHELL -ilc 'command -v node'` finds it (`$SHELL -ic` for csh and tcsh), then restart the app |
| Which `git` does the app use? | The first one on your login shell's `PATH`: `$SHELL -ilc 'command -v git'`. On Windows, the first one on your `PATH`, or the one of Git for Windows |

## Not included (yet)

Giteneitor is deliberately small. There is no history (log) view, stash, tags or blame yet, and there will be no
terminal, chat or editor: your agent already has them. The state of pull requests is only for GitHub.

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
| `GITENEITOR_AGENTS=/path` | Use this folder for what the agents and the app tell each other |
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
