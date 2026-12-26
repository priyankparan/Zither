#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX="${PREFIX:-$HOME/.local}"
INSTALL_BIN="$PREFIX/bin/zither"

if [[ -f "$ROOT/zither" ]]; then
    BIN_SRC="$ROOT/zither"
    echo "Using prebuilt binary: $BIN_SRC"
elif [[ -f "$ROOT/Cargo.toml" ]]; then
    if ! command -v cargo >/dev/null 2>&1; then
        echo "Error: cargo (Rust toolchain) is required to build Zither from source." >&2
        echo "Install Rust with: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
        exit 1
    fi
    cargo build --release --manifest-path "$ROOT/Cargo.toml"
    BIN_SRC="$ROOT/target/release/zither"
else
    echo "Error: could not find prebuilt 'zither' binary or 'Cargo.toml' in $ROOT" >&2
    exit 1
fi

mkdir -p "$PREFIX/bin"
cp "$BIN_SRC" "$INSTALL_BIN"
chmod 755 "$INSTALL_BIN"

echo "Installed zither command to $INSTALL_BIN"

# Runtime dependency checks
MISSING=()
command -v yt-dlp >/dev/null 2>&1 || MISSING+=("yt-dlp")
command -v mpv >/dev/null 2>&1 || MISSING+=("mpv")
if [[ ${#MISSING[@]} -gt 0 ]]; then
    echo ""
    echo "Warning: missing required runtime tool(s): ${MISSING[*]}"
    echo "Install them with your package manager before playing music:"
    echo "  Arch:          sudo pacman -S ${MISSING[*]}"
    echo "  Ubuntu/Debian: sudo apt install -y ${MISSING[*]}"
    echo "  Fedora:        sudo dnf install -y ${MISSING[*]}"
    echo "(On Ubuntu/Debian, if playback fails due to an old yt-dlp, install the latest release via pipx or GitHub.)"
fi

# PATH check
case ":${PATH}:" in
    *":$PREFIX/bin:"*) ;;
    *)
        echo ""
        echo "Note: $PREFIX/bin is not in your PATH."
        echo "Add this line to ~/.bashrc or ~/.zshrc and restart your terminal:"
        echo "  export PATH=\"$PREFIX/bin:\$PATH\""
        ;;
esac
