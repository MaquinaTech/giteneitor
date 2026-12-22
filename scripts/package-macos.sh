#!/bin/bash
# Builds the app for Apple silicon and Intel, and packages it for macOS in target/packages: a .dmg, signed ad hoc.
#
# With GITENEITOR_SIGN_IDENTITY ("Developer ID Application: Name (TEAMID)") the app and the .dmg are signed with it. If
# GITENEITOR_NOTARY_PROFILE is also set (a profile saved with `xcrun notarytool store-credentials`), the .dmg is
# notarized by Apple and stapled. Without them, everything is as before.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/target/packages"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/crates/app/Cargo.toml" | head -1)"
DMG="$OUT/Giteneitor-$VERSION-macos.dmg"

GITENEITOR_UNIVERSAL=1 "$ROOT/scripts/build-macos-app.sh"

echo "→ Packaging the .dmg…"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$OUT"
cp -R "$ROOT/target/macos/Giteneitor.app" "$WORK/"
ln -s /Applications "$WORK/Applications"
hdiutil create -quiet -ov -volname Giteneitor -srcfolder "$WORK" -fs HFS+ -format ULMO "$DMG"

if [[ -n "${GITENEITOR_SIGN_IDENTITY:-}" ]]; then
    echo "→ Signing the .dmg…"
    codesign --force --timestamp --sign "$GITENEITOR_SIGN_IDENTITY" "$DMG"
    if [[ -n "${GITENEITOR_NOTARY_PROFILE:-}" ]]; then
        echo "→ Notarizing (it can take a few minutes)…"
        RESULT="$(xcrun notarytool submit "$DMG" --keychain-profile "$GITENEITOR_NOTARY_PROFILE" --wait 2>&1)" || {
            echo "$RESULT" >&2
            exit 1
        }
        echo "$RESULT"
        # With --wait it can finish without error and still be rejected.
        grep -q 'status: Accepted' <<<"$RESULT" || { echo "Apple did not accept it." >&2; exit 1; }
        xcrun stapler staple "$DMG"
    fi
fi
echo "✓ $DMG ($(du -h "$DMG" | cut -f1))"
