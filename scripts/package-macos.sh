#!/bin/bash
# Builds the app for Apple silicon and Intel, and packages it for macOS in target/packages: a .dmg, signed ad hoc.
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
echo "✓ $DMG ($(du -h "$DMG" | cut -f1))"
