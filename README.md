# Zither

Lightweight, ad-free terminal YouTube Music player for Linux, backed by `yt-dlp`, `mpv`, and native MPRIS2 metadata for Last.fm (Pano Scrobbler) and Wayland shells (Noctalia).

## Features
- **Instant `curses` TUI** — zero external Python TUI dependencies, inherits your terminal's color palette
- **Direct `yt-dlp` search & playlists** — bypasses broken Invidious pools and `c=ANDROID` 403s
- **Headless `mpv` audio playback** — streams best audio with live progress bar, seek, volume, shuffle, and repeat
- **Built-in MPRIS2 (`org.mpris.MediaPlayer2.zither`)** — sends clean `Artist` and `Title` metadata to Pano Scrobbler (Last.fm), `playerctl`, and desktop media widgets

## Requirements
- `python3` (with `dbus-python` and `PyGObject` for MPRIS2)
- `yt-dlp`
- `mpv`

## Run
```bash
./bin/zither
```

## Keybinds
- `/` or `s` — Search YouTube / paste playlist URL
- `j` / `k` or `↑` / `↓` — Move selection
- `Enter` — Play selected track
- `Space` — Play / Pause
- `n` / `p` — Next / Previous track
- `←` / `→` — Seek ±5s
- `+` / `-` — Volume ±5%
- `r` — Toggle shuffle
- `l` — Toggle repeat
- `q` — Quit
