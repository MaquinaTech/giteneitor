#!/bin/bash
# Builds Giteneitor for this Mac and installs it in /Applications, or in ~/Applications when /Applications is not
# writable. A running copy is asked to quit first; if it does not, nothing is replaced.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
"$ROOT/scripts/build-macos-app.sh"
APP="$ROOT/target/macos/Giteneitor.app"

DEST="/Applications"
if [[ ! -w "$DEST" || ( -e "$DEST/Giteneitor.app" && ! -w "$DEST/Giteneitor.app" ) ]]; then
    DEST="$HOME/Applications"
    mkdir -p "$DEST"
    echo "→ /Applications is not writable: installing in $DEST instead."
fi

if pgrep -xq Giteneitor; then
    echo "→ Asking Giteneitor to quit…"
    # Asking by Apple Event lets the app finish running git operations; macOS may ask once to allow it.
    osascript -e 'tell application id "io.github.maquinatech.giteneitor" to quit' >/dev/null 2>&1 || true
    for _ in $(seq 1 20); do
        pgrep -xq Giteneitor || break
        sleep 0.5
    done
    if pgrep -xq Giteneitor; then
        echo "Giteneitor is still running. Quit it (⌘Q) and run this script again." >&2
        exit 1
    fi
fi

rm -rf "$DEST/Giteneitor.app"
cp -R "$APP" "$DEST/"
echo "✓ Installed in $DEST/Giteneitor.app"
