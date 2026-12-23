#!/usr/bin/env bash
# Builds dist/Carmine-x86_64.AppImage in a Debian 12 container (docker, curl).
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"
cache=${XDG_CACHE_HOME:-$HOME/.cache}/carmine-build
mkdir -p "$cache/target" "$cache/cargo" dist

fetch() { # NAME URL SHA256
    echo "$3  $cache/$1" | sha256sum -c --status 2>/dev/null && return
    curl -fsSL -o "$cache/$1.part" "$2"
    echo "$3  $cache/$1.part" | sha256sum -c --quiet
    mv "$cache/$1.part" "$cache/$1"
}
fetch appimagetool https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
    ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
fetch runtime https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
    2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
chmod +x "$cache/appimagetool"

docker build -q -t carmine-build packaging >/dev/null
docker run --rm --user "$(id -u):$(id -g)" -v "$PWD:/src:ro" -v "$cache/target:/target" -v "$cache/cargo:/cargo" \
    -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=/target -w /src carmine-build cargo build --release --locked

app=$cache/Carmine.AppDir
rm -rf "$app"
install -Dm755 "$cache/target/release/carmine" "$app/usr/bin/carmine"
install -Dm644 packaging/carmine.desktop "$app/usr/share/applications/carmine.desktop"
install -Dm644 ui/icon.svg "$app/usr/share/icons/hicolor/scalable/apps/carmine.svg"
for png in packaging/icons/*.png; do
    size=$(basename "$png" .png)
    install -Dm644 "$png" "$app/usr/share/icons/hicolor/${size}x$size/apps/carmine.png"
done
ln -s usr/bin/carmine "$app/AppRun"
ln -s usr/share/applications/carmine.desktop "$app/carmine.desktop"
# file managers want a real PNG here, not a link to an SVG
cp packaging/icons/256.png "$app/carmine.png"
cp packaging/icons/256.png "$app/.DirIcon"
install -Dm644 ui/icons/LICENSE "$app/usr/share/licenses/papicons/LICENSE"
ARCH=x86_64 "$cache/appimagetool" --appimage-extract-and-run --no-appstream --runtime-file "$cache/runtime" "$app" "$cache/Carmine.AppImage"
mv -f "$cache/Carmine.AppImage" dist/Carmine-x86_64.AppImage
