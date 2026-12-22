# Packages

| System | File | Built by | Needs |
|---|---|---|---|
| macOS 15 or later, Apple silicon and Intel | `Giteneitor-<version>-macos.dmg` | `scripts/package-macos.sh` | git |
| Windows 10 (1809) or later, 64-bit | `Giteneitor-<version>-windows-x64-setup.exe` | `packaging/windows/giteneitor.iss` (Inno Setup 6) | [Git for Windows](https://gitforwindows.org) |
| Debian 12, Ubuntu 22.04 or later, 64-bit | `giteneitor_<version>_amd64.deb` | `scripts/package-linux.sh` | installed with it |
| Other Linux distributions with glibc 2.35 or later | `Giteneitor-<version>-linux-x86_64.AppImage` | `scripts/package-linux.sh` | git |

They are left in `target/packages`. The version is the one in `crates/app/Cargo.toml`.

The [Packages workflow](../.github/workflows/packages.yml) builds them all, installs each one on a clean machine, opens
the app with two repositories and keeps a picture of the screen. The files are artifacts of its runs: nothing is
published.

None of them is signed with a paid certificate, so macOS and Windows warn when a downloaded copy is opened for the first
time.

- **macOS:** open it once, then System Settings > Privacy & Security > Open Anyway.
- **Windows:** "More info" > "Run anyway".

The icons of Windows and Linux come from the one of macOS: see `icons/make.py`.
