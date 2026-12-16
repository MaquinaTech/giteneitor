#!/bin/bash
# Builds Giteneitor in release mode and packages it as dist/Giteneitor.app (ad-hoc signed).
# Xcode is not needed: the Command Line Tools are enough.
#
#   GITENEITOR_JOBS=2 ./scripts/build-app.sh     # fewer parallel compile jobs
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/dist/Giteneitor.app"
source "$ROOT/scripts/sdk.sh"

echo "→ Building (release)…"
swift build -c release --package-path "$ROOT/App" ${SDK_ARGS[@]+"${SDK_ARGS[@]}"} 2>&1 | (grep -v "search path" || true)
BIN_DIR="$(swift build -c release --package-path "$ROOT/App" ${SDK_ARGS[@]+"${SDK_ARGS[@]}"} --show-bin-path 2>/dev/null)"
[[ -x "$BIN_DIR/Giteneitor" ]] || { echo "The executable was not built." >&2; exit 1; }

echo "→ Packaging…"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN_DIR/Giteneitor" "$APP/Contents/MacOS/Giteneitor"
cp "$ROOT/App/Resources/Info.plist" "$APP/Contents/Info.plist"
# The app's translations (Bundle.main) and the Core package's resource bundle (its own translations).
cp -R "$ROOT"/App/Resources/*.lproj "$APP/Contents/Resources/"
CORE_BUNDLE="$BIN_DIR/GiteneitorCore_GiteneitorCore.bundle"
[[ -d "$CORE_BUNDLE" ]] || { echo "Missing $CORE_BUNDLE." >&2; exit 1; }
cp -R "$CORE_BUNDLE" "$APP/Contents/Resources/"

# Version from the latest tag (v1.2.3 → 1.2.3) and build number from the commit count, when available.
if VERSION="$(git -C "$ROOT" describe --tags --abbrev=0 2>/dev/null)"; then
    /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString ${VERSION#v}" "$APP/Contents/Info.plist"
fi
if BUILD="$(git -C "$ROOT" rev-list --count HEAD 2>/dev/null)"; then
    /usr/libexec/PlistBuddy -c "Set :CFBundleVersion $BUILD" "$APP/Contents/Info.plist"
fi

ICONSET="$ROOT/.build/AppIcon.iconset"
if [[ ! -f "$ROOT/.build/AppIcon.icns" || "$ROOT/scripts/make-icon.swift" -nt "$ROOT/.build/AppIcon.icns" ]]; then
    echo "→ Generating the icon…"
    rm -rf "$ICONSET"
    mkdir -p "$ROOT/.build"
    swift "$ROOT/scripts/make-icon.swift" "$ICONSET"
    iconutil -c icns "$ICONSET" -o "$ROOT/.build/AppIcon.icns"
fi
cp "$ROOT/.build/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"

echo "→ Signing (ad-hoc)…"
codesign --force --sign - --timestamp=none "$APP"

SIZE="$(du -sh "$APP" | cut -f1)"
echo "✓ $APP ($SIZE)"
