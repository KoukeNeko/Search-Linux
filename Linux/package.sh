#!/bin/sh
# Makes search-browser_amd64.deb from the release binary.
# Run after `cargo build --release`. BUILD=n adds +n to the version.
set -eu
cd "$(dirname "$0")"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)${BUILD:++$BUILD}
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT

install -Dm755 target/release/search-browser "$root/usr/bin/search-browser"
install -Dm644 data/app.searchbrowser.Search.desktop "$root/usr/share/applications/app.searchbrowser.Search.desktop"
install -Dm644 data/app.searchbrowser.Search.svg "$root/usr/share/icons/hicolor/scalable/apps/app.searchbrowser.Search.svg"
install -Dm644 data/app.searchbrowser.Search.policy "$root/usr/share/polkit-1/actions/app.searchbrowser.Search.policy"
install -Dm644 ../LICENSE "$root/usr/share/doc/search-browser/copyright"

mkdir -p "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<EOF
Package: search-browser
Version: $version
Architecture: amd64
Maintainer: KoukeNeko <KoukeNeko@users.noreply.github.com>
Depends: libwebkitgtk-6.0-4, libadwaita-1-0 (>= 1.5), libgtk-4-1 (>= 4.12)
Section: web
Priority: optional
Homepage: https://github.com/KoukeNeko/Search-Linux
Description: Search, a small, fast, quiet web browser
 One field, tabs down the left, nothing in the way. The unofficial Linux
 port of Search by Office Commun, on WebKitGTK.
EOF

dpkg-deb --build --root-owner-group "$root" search-browser_amd64.deb
