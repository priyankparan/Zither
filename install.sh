#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
INSTALL_BIN="$HOME/.local/bin/zither"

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

install -Dm755 "$BIN_SRC" "$INSTALL_BIN"
mkdir -p "$HOME/.local/share/applications"

if command -v kitty >/dev/null 2>&1; then
    cat > "$HOME/.local/share/applications/zither.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Zither
Comment=Lightweight terminal YouTube Music player
Exec=kitty --class zither -e "$INSTALL_BIN"
Icon=multimedia-player
Terminal=false
Categories=AudioVideo;Audio;Music;Player;
StartupWMClass=zither
EOF
else
    cat > "$HOME/.local/share/applications/zither.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Zither
Comment=Lightweight terminal YouTube Music player
Exec="$INSTALL_BIN"
Icon=multimedia-player
Terminal=true
Categories=AudioVideo;Audio;Music;Player;
EOF
fi

echo "Installed zither to $INSTALL_BIN"
echo "Desktop entry written to $HOME/.local/share/applications/zither.desktop"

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
    *":$HOME/.local/bin:"*) ;;
    *)
        echo ""
        echo "Note: $HOME/.local/bin is not in your PATH."
        echo "Add this line to ~/.bashrc or ~/.zshrc and restart your terminal:"
        echo '  export PATH="$HOME/.local/bin:$PATH"'
        ;;
esac
