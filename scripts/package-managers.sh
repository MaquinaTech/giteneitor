#!/bin/bash
# Fills in the cask of Homebrew and the manifests of winget for a version, with the checksums of its installers.
#
#   ./scripts/package-managers.sh 2.0.1
#
# The checksums come from target/packages if the installers are there, and from the assets of the GitHub release if not.
# The result is left in target/packages/managers: it publishes nothing.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="${1:?Which version? ./scripts/package-managers.sh 2.0.1}"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.]+)?$ ]] || { echo "$VERSION is not a version." >&2; exit 1; }
PACKAGES="$ROOT/target/packages"
OUT="$PACKAGES/managers"
RELEASE="https://github.com/MaquinaTech/giteneitor/releases/download/v$VERSION"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# checksum <file name>
checksum() {
    local file="$1"
    if [[ -f "$PACKAGES/$file" ]]; then
        shasum -a 256 "$PACKAGES/$file" | cut -d' ' -f1
    else
        echo "→ Downloading $file from the release…" >&2
        curl -fsSL -o "$WORK/$file" "$RELEASE/$file"
        shasum -a 256 "$WORK/$file" | cut -d' ' -f1
    fi
}

SHA_DMG="$(checksum "Giteneitor-$VERSION-macos.dmg")"
SHA_EXE="$(checksum "Giteneitor-$VERSION-windows-x64-setup.exe")"

# fill <template> <destination> <checksum>
fill() {
    sed -e "s/@VERSION@/$VERSION/g" -e "s/@SHA256@/$3/g" "$1" >"$2"
    ! grep -q '@[A-Z0-9_]*@' "$2" || { echo "$2 still has a placeholder." >&2; exit 1; }
}

rm -rf "$OUT"
mkdir -p "$OUT/winget"
fill "$ROOT/packaging/homebrew/giteneitor.rb" "$OUT/giteneitor.rb" "$SHA_DMG"
for template in "$ROOT"/packaging/winget/*.yaml; do
    case "$template" in
        *.installer.yaml) sha="$SHA_EXE" ;;
        *) sha="" ;;
    esac
    fill "$template" "$OUT/winget/$(basename "$template")" "$sha"
done

echo "✓ $OUT"
echo "  dmg $SHA_DMG"
echo "  exe $SHA_EXE"
