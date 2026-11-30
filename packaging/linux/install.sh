#!/bin/sh
# Installs YourTURN for the current user (no root needed):
#   ~/.local/bin/yourturn, a menu entry and the icon.
# Run from the extracted release folder:  ./install.sh
# Uninstall:                              ./install.sh --uninstall
set -eu

DIR="$(cd "$(dirname "$0")" && pwd)"
BIN="${HOME}/.local/bin"
APPS="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICONS="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/256x256/apps"

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$BIN/yourturn" "$APPS/yourturn.desktop" "$ICONS/yourturn.png"
    echo "YourTURN removed. Your settings are kept in ~/.config/yourturn/."
    exit 0
fi

mkdir -p "$BIN" "$APPS" "$ICONS"
install -m 755 "$DIR/yourturn" "$BIN/yourturn"
install -m 644 "$DIR/yourturn.png" "$ICONS/yourturn.png"
sed "s|^Exec=.*|Exec=$BIN/yourturn|" "$DIR/yourturn.desktop" > "$APPS/yourturn.desktop"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APPS" || true

echo "Installed: $BIN/yourturn"
echo "Open \"YourTURN\" from your app menu, or run 'yourturn --help' in a terminal."
case ":$PATH:" in
    *":$BIN:"*) ;;
    *) echo "Note: add $BIN to your PATH to run 'yourturn' from any terminal." ;;
esac
