#!/bin/bash
# Opens an installed app as a new user would, with two repositories, and checks that it finds them and keeps running.
# For the CI: it REPLACES the app's preferences.
#
#   ./scripts/try-package.sh /path/to/giteneitor picture.png
set -euo pipefail

[[ -n "${CI:-}" ]] || { echo "It replaces the app's preferences: only for the CI." >&2; exit 1; }
APP="$1"
PICTURE="$2"
DEMO="$HOME/giteneitor-demo"

case "$(uname -s)" in
    Darwin) CONFIG="$HOME/Library/Application Support/Giteneitor" CACHE="$HOME/Library/Caches/Giteneitor" ;;
    Linux) CONFIG="$HOME/.config/giteneitor" CACHE="$HOME/.cache/giteneitor" ;;
    *) CONFIG="$(cygpath "$APPDATA")/Giteneitor" CACHE="$(cygpath "$LOCALAPPDATA")/Giteneitor" ;;
esac

rm -rf "$DEMO" "$CONFIG" "$CACHE"
for repo in web-app api-server; do
    mkdir -p "$DEMO/shop/$repo"
    cd "$DEMO/shop/$repo"
    git init -q -b main
    printf 'one\ntwo\nthree\n' > notes.txt
    git add . && git -c user.name=Demo -c user.email=demo@example.com commit -qm "First version"
    printf 'one\n2\nthree\nfour\n' > notes.txt
done
cd "$DEMO"
ROOT="$DEMO"
if command -v cygpath > /dev/null; then ROOT="$(cygpath -m "$DEMO")"; fi
mkdir -p "$CONFIG"
printf '{"rootFolders":["%s"],"showMenuBarExtra":true}' "$ROOT" > "$CONFIG/settings.json"
printf '{"selected":"%s/shop/web-app"}' "$ROOT" > "$CONFIG/window.json"

"$APP" > "$DEMO/log.txt" 2>&1 &
PID=$!
trap 'kill $PID 2> /dev/null || true' EXIT
sleep 12
cat "$DEMO/log.txt"
kill -0 $PID || { wait $PID && code=0 || code=$?; echo "The app ended with $code." >&2; exit 1; }

case "$(uname -s)" in
    Darwin) footprint $PID | grep phys_footprint: ;;
    Linux) echo "Memory: $(sudo awk '/^Pss:/ { print int($2 / 1024) " MB (proportional)" }' "/proc/$(pgrep -n giteneitor)/smaps_rollup")" ;;
    *) powershell -NoProfile -Command "Get-Process Giteneitor | ForEach-Object {
        'Memory: {0:N0} MB private, {1:N0} MB working set' -f (\$_.PrivateMemorySize64 / 1MB), (\$_.WorkingSet64 / 1MB) }" ;;
esac

mkdir -p "$(dirname "$PICTURE")"
case "$(uname -s)" in
    Darwin) screencapture -x "$PICTURE" || echo "No picture." ;;
    Linux) import -window root "$PICTURE"; xwininfo -root -tree | grep '"io.github.maquinatech.giteneitor"' ;;
    *) powershell -NoProfile -Command "
        Add-Type -AssemblyName System.Windows.Forms, System.Drawing
        \$area = [System.Windows.Forms.SystemInformation]::VirtualScreen
        \$image = New-Object System.Drawing.Bitmap \$area.Width, \$area.Height
        [System.Drawing.Graphics]::FromImage(\$image).CopyFromScreen(\$area.Location, [System.Drawing.Point]::Empty, \$area.Size)
        \$image.Save('$(cygpath -w "$PICTURE")')" || echo "No picture." ;;
esac

for repo in web-app api-server; do
    grep -q "$repo" "$CACHE/repositories.json" || { echo "$repo was not found." >&2; exit 1; }
done
echo "✓ It runs and finds the repositories."
if [[ -n "${THEN:-}" ]]; then eval "$THEN"; fi
