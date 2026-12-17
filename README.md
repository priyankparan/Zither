# Zither

Lightweight, ad-free monochrome terminal YouTube Music player written in Rust (`ratatui` + `tokio`), backed by native Innertube sync, `yt-dlp`, `mpv`, and native MPRIS2 metadata for Last.fm (Pano Scrobbler) and Wayland shells.

## Features
- **Fast Monochrome TUI (`ratatui` + `crossterm`)** — sub-millisecond rendering, inherits your terminal's color palette, includes clickable **`[ ? Help ]`** header button
- **Native YouTube Music Browser OAuth & Two-Way Sync** — opens your browser automatically via Google Device OAuth and syncs Liked Songs, History, and Playlists
- **Searchable Query History (`R` / `Ctrl+R`)** — live-filtered past queries, `↑`/`↓` inline recall inside Search, and `Ctrl+D` removal
- **Track Queue Management (`Q`)** — view upcoming tracks, enqueue (`e`) or play next (`E`), reorder (`K`/`J` or `[`/`]`), remove (`d`), clear upcoming (`C`), and save as a playlist (`S`)
- **Direct `yt-dlp` fallback & headless `mpv` IPC playback** — in-memory stream URL caching with strict teardown
- **Two-way System Volume Sync** — interactive volume slider (`v`) & mute (`m`) synced with `wpctl`, `pactl`, or `amixer`
- **Built-in MPRIS2 (`org.mpris.MediaPlayer2.zither`)** — pure-Rust D-Bus (`zbus`) metadata for scrobblers and desktop media widgets
- **Clean Exit Cache Wipe** — automatically removes `$XDG_CACHE_HOME/zither`, temporary `/tmp/zither-*` sockets/files, and in-memory stream caches on quit, `Ctrl+C`, `SIGTERM`, `SIGHUP`, or panic, while preserving OAuth tokens, playlists, saved tracks, and history in `$XDG_DATA_HOME/zither`

## Requirements
- Rust toolchain (`cargo`) to build from source (`./bin/zither` auto-builds release on first run)
- `yt-dlp`
- `mpv`
- Optional: `wpctl`, `pactl`, or `amixer` for system volume sync
- Optional: D-Bus user session for MPRIS2

## Run
```bash
./bin/zither
```

### YouTube Music Sync Setup (Browser OAuth)
1. Create a Google Cloud **OAuth Client ID** of type **TVs and Limited Input devices** with **YouTube Data API v3** enabled.
2. Either set `ZITHER_YTMUSIC_CLIENT_ID` and `ZITHER_YTMUSIC_CLIENT_SECRET`, or enter them when prompted.
3. Press `O` inside Zither (or run `./bin/zither auth`) to automatically open your browser and authorize your account.

## Keybinds
- `?` — Toggle Help overlay (or click `[ ? Help ]`)
- `1`–`5` — Launch Quick Mixes from Home
- `/` or `s` — Search YouTube Music or paste playlist URL (`↑`/`↓` recalls past queries)
- `R` or `Ctrl+R` — Open searchable query history modal
- `H` / `t` / `Q` / `P` — Switch between Home, Tracks, Queue, and Playlists views (`Tab` toggles Tracks/Queue)
- `j` / `k` or `↑` / `↓` — Move selection
- `Enter` — Play track / activate playlist / launch Mix
- `e` / `E` — Enqueue track at end / insert as Play Next
- `K` / `J` or `[` / `]` — Move queued song up / down (`Shift+↑` / `Shift+↓` also supported)
- `d` / `C` — Remove selected queued song / clear upcoming queue (or delete playlist item in Playlists)
- `b` — Save / unsave track (syncs Like rating if connected)
- `c` / `S` / `a` — Create playlist, save queue as playlist, add track to playlist
- `O` / `y` — YouTube Music browser OAuth modal / sync now
- `Space` / `n` / `p` / `←` / `→` — Play/Pause, Next, Previous, Seek ±5s
- `v` / `m` / `+` / `-` — Interactive volume slider, Mute toggle, Volume ±5%
- `r` / `l` — Toggle shuffle / repeat
- `q` — Quit & clear all caches
