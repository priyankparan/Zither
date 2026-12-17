#!/usr/bin/env bash
set -euo pipefail

PURGE=0
if [ "${1:-}" = "--purge" ]; then
  PURGE=1
fi

rm -f "$HOME/.local/bin/zither"
rm -f "$HOME/.local/share/applications/zither.desktop"
rm -rf "${XDG_CACHE_HOME:-$HOME/.cache}/zither"
rm -f /tmp/zither-* 2>/dev/null || true

if [ "$PURGE" -eq 1 ]; then
  rm -rf "${XDG_DATA_HOME:-$HOME/.local/share}/zither"
  echo "Uninstalled Zither and purged user data."
else
  echo "Uninstalled Zither (kept user data in ${XDG_DATA_HOME:-$HOME/.local/share}/zither; pass --purge to remove it too)."
fi
