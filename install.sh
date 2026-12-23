#!/usr/bin/env bash
# Puts the AppImage in ~/Applications and in the applications menu (user install, no root).
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"
[ -f dist/Carmine-x86_64.AppImage ] || ./build-appimage.sh
share=${XDG_DATA_HOME:-$HOME/.local/share}
target=$HOME/Applications/Carmine-x86_64.AppImage
install -Dm755 dist/Carmine-x86_64.AppImage "$target"
install -Dm644 ui/icon.svg "$share/icons/hicolor/scalable/apps/carmine.svg"
mkdir -p "$share/applications"
sed "s|^Exec=.*|Exec=\"$target\"|" packaging/carmine.desktop > "$share/applications/carmine.desktop"
echo "Installé : Carmine est dans le menu."
