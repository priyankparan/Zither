#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cargo build --release --manifest-path "$ROOT/Cargo.toml"

install -Dm755 "$ROOT/target/release/zither" "$HOME/.local/bin/zither"
mkdir -p "$HOME/.local/share/applications"

cat > "$HOME/.local/share/applications/zither.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Zither
Comment=Lightweight terminal YouTube Music player
Exec=kitty --class zither -e $HOME/.local/bin/zither
Icon=multimedia-player
Terminal=false
Categories=AudioVideo;Audio;Music;Player;
StartupWMClass=zither
EOF

echo "Installed zither to $HOME/.local/bin/zither"
