#!/bin/bash
# Builds the app and packages it for Linux, in target/packages: a .deb and an AppImage.
#
# It runs on the oldest glibc it builds with: the CI uses Ubuntu 22.04. The libraries of the interface are needed to
# build (libfontconfig-dev) and to package (libxkbcommon-x11-0).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ID=io.github.maquinatech.giteneitor
OUT="$ROOT/target/packages"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/crates/app/Cargo.toml" | head -1)"
[[ "$(uname -m)" == x86_64 ]] || { echo "Only x86_64 is packaged." >&2; exit 1; }

echo "→ Building (release)…"
cargo build --release --locked --package giteneitor --manifest-path "$ROOT/Cargo.toml"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$OUT"

# What both have: usr/bin, the entry of the menu and the icons.
files() {
    install -Dm755 "$ROOT/target/release/giteneitor" "$1/usr/bin/giteneitor"
    install -Dm644 "$ROOT/packaging/linux/$ID.desktop" "$1/usr/share/applications/$ID.desktop"
    for size in 128 256 512; do
        install -Dm644 "$ROOT/packaging/icons/giteneitor-$size.png" "$1/usr/share/icons/hicolor/${size}x$size/apps/$ID.png"
    done
}

echo "→ Packaging the .deb…"
DEB="$WORK/deb"
files "$DEB"
install -Dm644 "$ROOT/LICENSE" "$DEB/usr/share/doc/giteneitor/copyright"
GLIBC="$(objdump -T "$ROOT/target/release/giteneitor" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1)"
mkdir -p "$DEB/DEBIAN"
# Most of the libraries are loaded while the app runs, so no tool can find them.
cat > "$DEB/DEBIAN/control" <<END
Package: giteneitor
Version: $VERSION
Architecture: amd64
Maintainer: MaquinaTech <MaquinaTech@users.noreply.github.com>
Homepage: https://github.com/MaquinaTech/giteneitor
Section: vcs
Priority: optional
Installed-Size: $(du -sk --exclude=DEBIAN "$DEB" | cut -f1)
Depends: git, libc6 (>= ${GLIBC#GLIBC_}), libgcc-s1, libfontconfig1, libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxrandr2, libwayland-client0
Recommends: xdg-desktop-portal
Description: Featherweight Git client for many repositories
 Shows the state of all your repositories, their changes and their branches,
 and commits, merges and resolves conflicts in them.
END
dpkg-deb --root-owner-group --build "$DEB" "$OUT/giteneitor_${VERSION}_amd64.deb"

echo "→ Packaging the AppImage…"
fetch() { # url, sha256, file
    curl -fsSL --retry 3 -o "$3" "$1"
    echo "$2  $3" | sha256sum -c --quiet
}
fetch https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
    ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 "$WORK/appimagetool"
fetch https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
    2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d "$WORK/runtime"
chmod +x "$WORK/appimagetool"

APPDIR="$WORK/Giteneitor.AppDir"
files "$APPDIR"
ln -s usr/bin/giteneitor "$APPDIR/AppRun"
ln -s "usr/share/applications/$ID.desktop" "$APPDIR/$ID.desktop"
ln -s "usr/share/icons/hicolor/256x256/apps/$ID.png" "$APPDIR/$ID.png"
ln -s "$ID.png" "$APPDIR/.DirIcon"
# Every desktop has the other libraries. The app looks for them in lib/giteneitor (build.rs), so nothing has to be set
# in the environment, which git, the editor and the terminal would inherit.
for library in libxkbcommon-x11.so.0 libxcb-xkb.so.1; do
    install -Dm644 "$(readlink -f "/usr/lib/x86_64-linux-gnu/$library")" "$APPDIR/usr/lib/giteneitor/$library"
done
ARCH=x86_64 "$WORK/appimagetool" --appimage-extract-and-run --no-appstream --runtime-file "$WORK/runtime" \
    "$APPDIR" "$OUT/Giteneitor-$VERSION-linux-x86_64.AppImage"

ls -lh "$OUT"
