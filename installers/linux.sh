#!/bin/sh
# Self-extracting installer. Build script replaces the three @...@ markers.
set -eu
install_root="${XDG_DATA_HOME:-$HOME/.local/share}/zakoland-launcher"
applications="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
bin_dir="${ZAKOLAND_BIN_DIR:-$HOME/.local/bin}"
if [ "${1:-}" = '--uninstall' ] || [ "$(basename "$0")" = 'uninstall.sh' ]; then
    if [ -L "$bin_dir/zakoland-launcher" ] && [ "$(readlink "$bin_dir/zakoland-launcher")" = "$install_root/app/ZakolandLauncher" ]; then
        rm "$bin_dir/zakoland-launcher"
    fi
    rm -f "$applications/pl.zakoland.launcher.desktop"
    rm -rf "$install_root/app" "$install_root/uninstall.sh"
    rmdir "$install_root" 2>/dev/null || true
    printf '%s\n' 'Launcher odinstalowany. Gra, Java i ustawienia gracza zostały zachowane.'
    exit 0
fi
if [ "${1:-}" != '' ]; then
    printf '%s\n' 'Użycie: sh instalator.run [--uninstall]' >&2
    exit 1
fi
if [ "$(uname -m)" != 'x86_64' ]; then
    printf '%s\n' 'Ten instalator wymaga Linuxa x86_64.' >&2
    exit 1
fi
mkdir -p "$install_root" "$applications" "$bin_dir"
stage=$(mktemp -d "$install_root/.install-XXXXXX")
cleanup() { rm -rf "$stage"; }
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
# Verify embedded payload before touching the installed application.
tail -n +@PAYLOAD_LINE@ "$0" > "$stage/package.tar.gz"
printf '%s  %s\n' '@SHA256@' "$stage/package.tar.gz" | sha256sum -c -
mkdir "$stage/new"
tar -xzf "$stage/package.tar.gz" -C "$stage/new" --strip-components=1
test -x "$stage/new/ZakolandLauncher"
if [ -d "$install_root/app" ]; then
    mv "$install_root/app" "$stage/previous"
fi
if ! mv "$stage/new" "$install_root/app"; then
    if [ -d "$stage/previous" ]; then mv "$stage/previous" "$install_root/app"; fi
    exit 1
fi
ln -sfn "$install_root/app/ZakolandLauncher" "$bin_dir/zakoland-launcher"
escaped_executable=$(printf '%s' "$install_root/app/ZakolandLauncher" | sed 's/\\/\\\\/g; s/"/\\"/g; s/\$/\\$/g; s/`/\\`/g; s/%/%%/g')
# Icon= is a plain string: spaces are fine, but a backslash or control character would be read
# as an escape or end the line, so such a path falls back to a theme icon.
app_icon="$install_root/app/zakoland.png"
case "$app_icon" in
    *\\*|*[[:cntrl:]]*) app_icon=applications-games ;;
esac
[ -f "$install_root/app/zakoland.png" ] || app_icon=applications-games
cat > "$applications/pl.zakoland.launcher.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Zakoland Launcher
Comment=Launcher serwera Minecraft Zakoland
Exec="$escaped_executable"
Icon=$app_icon
Terminal=false
Categories=Game;
StartupNotify=true
EOF
head -n @HEADER_LINES@ "$0" > "$install_root/uninstall.sh"
chmod +x "$install_root/uninstall.sh"
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$applications" >/dev/null 2>&1 || true
fi
printf '%s\n' 'Zakoland Launcher został zainstalowany. Uruchom go z menu aplikacji.'
printf 'Deinstalacja: "%s/uninstall.sh"\n' "$install_root"
exit 0
