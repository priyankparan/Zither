#!/usr/bin/env bash
set -euo pipefail

PURGE=0
if [ "${1:-}" = "--purge" ]; then
  PURGE=1
fi

PREFIX="${PREFIX:-$HOME/.local}"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
CACHE_HOME="${XDG_CACHE_HOME:-$HOME/.cache}"
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
TMP_BASE="${TMPDIR:-/tmp}"

rm -f "$PREFIX/bin/zither"
rm -f "$DATA_HOME/applications/zither.desktop"
rm -rf "$CACHE_HOME/zither"

# Remove stale temp files owned by this user, skipping live mpv sockets
for f in "$TMP_BASE"/zither-*; do
  [ -e "$f" ] || [ -L "$f" ] || continue
  [ -O "$f" ] || continue
  case "$f" in
    */zither-mpv-*.sock)
      pid="${f##*/zither-mpv-}"
      pid="${pid%.sock}"
      if [[ "$pid" =~ ^[0-9]+$ ]] && kill -0 "$pid" 2>/dev/null; then
        continue
      fi
      ;;
  esac
  rm -f "$f" 2>/dev/null || true
done

if [ "$PURGE" -eq 1 ]; then
  rm -rf "$DATA_HOME/zither" "$CONFIG_HOME/zither"
  echo "Uninstalled Zither and purged user data and config."
else
  echo "Uninstalled Zither (kept user data in $DATA_HOME/zither and config in $CONFIG_HOME/zither; pass --purge to remove them too)."
fi
