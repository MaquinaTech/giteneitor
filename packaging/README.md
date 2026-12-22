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

## Signing

Nothing is signed with a certificate until you set it up. Without the settings below everything is built as before.

**macOS** needs a paid Apple Developer Program membership, a "Developer ID Application" certificate and, to notarize,
an App Store Connect API key (a `.p8` file, its key ID and its issuer ID).

- Locally: put the certificate in your keychain, save the credentials once with
  `xcrun notarytool store-credentials <profile> --key AuthKey.p8 --key-id <id> --issuer <issuer>`, and run
  `GITENEITOR_SIGN_IDENTITY="Developer ID Application: Name (TEAMID)" GITENEITOR_NOTARY_PROFILE=<profile> \`
  `./scripts/package-macos.sh`.
  With only the identity it is signed but not notarized.
- The app is signed with the hardened runtime and a secure timestamp, and with no entitlements: it does not need
  any to start git, hooks and editors. Test the first signed build by opening a repository.
- On GitHub, repository secrets: `MACOS_CERTIFICATE_P12_BASE64` (the exported `.p12`, in base64),
  `MACOS_CERTIFICATE_PASSWORD`, and for notarizing `APPLE_NOTARY_KEY_P8_BASE64`, `APPLE_NOTARY_KEY_ID` and
  `APPLE_NOTARY_ISSUER`. The workflow uses a temporary keychain and deletes it at the end.

**Windows** needs one of these:

- A code signing certificate from a certificate authority, as a `.pfx`. Secrets: `WINDOWS_SIGN_PFX_BASE64` and
  `WINDOWS_SIGN_PFX_PASSWORD`.
- An Azure Artifact Signing account (formerly Trusted Signing) with its identity validation and a certificate profile.
  Secrets: `AZURE_TENANT_ID`, `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET` (an app registration with the "Certificate
  Profile Signer" role), `AZURE_SIGNING_ENDPOINT`, `AZURE_SIGNING_ACCOUNT` and `AZURE_SIGNING_PROFILE`.

The exe, the installer and the uninstaller are signed. Locally, set `GITENEITOR_SIGN_PFX` and
`GITENEITOR_SIGN_PFX_PASSWORD`, or `GITENEITOR_SIGN_DLIB` and `GITENEITOR_SIGN_METADATA`, and pass the signing tool
to Inno Setup (`scripts/sign-windows.ps1` signs one file):

`iscc /DVersion=X /DSign "/Sgiteneitor=powershell.exe -NoProfile -File $qC:\path\sign-windows.ps1$q $f"`
`packaging\windows\giteneitor.iss`.

Pull requests from forks and runs without the secrets build and test as before.

## Homebrew and winget

`scripts/package-managers.sh <version>` fills in `homebrew/giteneitor.rb` and `winget/*.yaml` with the checksums of
the installers of that version (from `target/packages`, or else from the GitHub release) and writes them to
`target/packages/managers`. Do it after publishing the release.

- **Homebrew:** create the repository `MaquinaTech/homebrew-tap` once, and copy the cask to `Casks/giteneitor.rb`.
  Then `brew install --cask maquinatech/tap/giteneitor`. The cask does not remove the quarantine: until the dmg is
  notarized, Gatekeeper asks as it does for a download.
- **winget:** copy `managers/winget/*` to `manifests/m/MaquinaTech/Giteneitor/<version>/` in a fork of
  [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs) and open a pull request, or run
  `wingetcreate update MaquinaTech.Giteneitor --version <version> --urls <exe url> --submit`. Check them first with
  `winget validate <folder>`.
