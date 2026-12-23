#!/usr/bin/env bash
# Puts the AppImage in ~/Applications and in the applications menu (user install, no root).
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"
[ -f dist/Carmine-x86_64.AppImage ] || ./build-appimage.sh
share=${XDG_DATA_HOME:-$HOME/.local/share}
target=$HOME/Applications/Carmine-x86_64.AppImage
install -Dm755 dist/Carmine-x86_64.AppImage "$target"
install -Dm644 ui/icon.svg "$share/icons/hicolor/scalable/apps/carmine.svg"
for png in packaging/icons/*.png; do
    size=$(basename "$png" .png)
    install -Dm644 "$png" "$share/icons/hicolor/${size}x$size/apps/carmine.png"
done
mkdir -p "$share/applications"
sed "s|^Exec=.*|Exec=\"$target\"|" packaging/carmine.desktop > "$share/applications/carmine.desktop"
# desktops keep a cache of icons and menu entries: without this the new icon can stay missing
if command -v gtk-update-icon-cache >/dev/null; then gtk-update-icon-cache -qft "$share/icons/hicolor" || true; fi
if command -v kbuildsycoca6 >/dev/null; then kbuildsycoca6 >/dev/null 2>&1 || true; fi
if command -v dbus-send >/dev/null; then dbus-send --session --type=signal /KIconLoader org.kde.KIconLoader.iconChanged int32:0 || true; fi
echo "Installé : Carmine est dans le menu."
