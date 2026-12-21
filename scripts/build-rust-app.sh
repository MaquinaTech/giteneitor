#!/bin/bash
# Builds the Rust app in release mode and packages it as a macOS app (ad-hoc signed).
#
#   ./scripts/build-rust-app.sh [folder]     # folder: where Giteneitor.app goes, target/macos by default
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="${1:-$ROOT/target/macos}/Giteneitor.app"
[[ ! -e "$APP" || "$APP" == "$ROOT/target/"* ]] || { echo "$APP already exists." >&2; exit 1; }

echo "→ Building (release)…"
cargo build --release --package giteneitor --manifest-path "$ROOT/Cargo.toml"

echo "→ Packaging…"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$ROOT/target/release/giteneitor" "$APP/Contents/MacOS/Giteneitor"
cp "$ROOT/App/Resources/Info.plist" "$APP/Contents/Info.plist"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/crates/app/Cargo.toml" | head -1)"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $(git -C "$ROOT" rev-list --count HEAD)" "$APP/Contents/Info.plist"

ICON="$ROOT/target/AppIcon.icns"
if [[ ! -f "$ICON" || "$ROOT/scripts/make-icon.swift" -nt "$ICON" ]]; then
    echo "→ Generating the icon…"
    rm -rf "$ROOT/target/AppIcon.iconset"
    swift "$ROOT/scripts/make-icon.swift" "$ROOT/target/AppIcon.iconset"
    iconutil -c icns "$ROOT/target/AppIcon.iconset" -o "$ICON"
fi
cp "$ICON" "$APP/Contents/Resources/AppIcon.icns"

echo "→ Signing (ad-hoc)…"
codesign --force --sign - --timestamp=none "$APP"
echo "✓ $APP ($(du -sh "$APP" | cut -f1))"
