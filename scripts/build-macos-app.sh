#!/bin/bash
# Builds the app in release mode and packages it as a macOS app (ad-hoc signed).
#
#   ./scripts/build-macos-app.sh [folder]     # folder: where Giteneitor.app goes, target/macos by default
#   GITENEITOR_UNIVERSAL=1 ./scripts/build-macos-app.sh     # for Apple silicon and Intel, not only for this Mac
#   GITENEITOR_SIGN_IDENTITY="Developer ID Application: Name (TEAMID)" ./scripts/build-macos-app.sh
#       # signs with that identity (hardened runtime, secure timestamp) instead of ad hoc
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="${1:-$ROOT/target/macos}/Giteneitor.app"
[[ ! -e "$APP" || "$APP" == "$ROOT/target/"* ]] || { echo "$APP already exists." >&2; exit 1; }

echo "→ Building (release)…"
# The oldest macOS where it runs: the CI checks it there.
export MACOSX_DEPLOYMENT_TARGET=15.0
BINARIES=()
if [[ -n "${GITENEITOR_UNIVERSAL:-}" ]]; then
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
        rustup target add "$target"
        cargo build --release --locked --package giteneitor --target "$target" --manifest-path "$ROOT/Cargo.toml"
        BINARIES+=("$ROOT/target/$target/release/giteneitor")
    done
else
    cargo build --release --locked --package giteneitor --manifest-path "$ROOT/Cargo.toml"
    BINARIES+=("$ROOT/target/release/giteneitor")
fi

echo "→ Packaging…"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create "${BINARIES[@]}" -output "$APP/Contents/MacOS/Giteneitor"
cp "$ROOT/packaging/macos/Info.plist" "$APP/Contents/Info.plist"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/crates/app/Cargo.toml" | head -1)"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :LSMinimumSystemVersion $MACOSX_DEPLOYMENT_TARGET" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $(git -C "$ROOT" rev-list --count HEAD)" "$APP/Contents/Info.plist"

ICON="$ROOT/target/AppIcon.icns"
if [[ ! -f "$ICON" || "$ROOT/scripts/make-icon.swift" -nt "$ICON" ]]; then
    echo "→ Generating the icon…"
    rm -rf "$ROOT/target/AppIcon.iconset"
    swift "$ROOT/scripts/make-icon.swift" "$ROOT/target/AppIcon.iconset"
    iconutil -c icns "$ROOT/target/AppIcon.iconset" -o "$ICON"
fi
cp "$ICON" "$APP/Contents/Resources/AppIcon.icns"

if [[ -n "${GITENEITOR_SIGN_IDENTITY:-}" ]]; then
    echo "→ Signing (Developer ID, hardened runtime)…"
    # No entitlements: the app only starts other programs (git, hooks, editors), which the hardened runtime allows.
    codesign --force --options runtime --timestamp --sign "$GITENEITOR_SIGN_IDENTITY" "$APP"
    codesign --verify --strict --verbose=2 "$APP"
else
    echo "→ Signing (ad-hoc)…"
    codesign --force --sign - --timestamp=none "$APP"
fi
echo "✓ $APP ($(du -sh "$APP" | cut -f1))"
