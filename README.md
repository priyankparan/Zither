# Zither

Lightweight, ad-free monochrome terminal YouTube Music player written in Rust (`ratatui` + `tokio`), backed by YouTube Music InnerTube (`WEB_REMIX`), `yt-dlp`, `mpv`, and native MPRIS2 metadata for Last.fm (Pano Scrobbler) and Wayland shells.

## Features
- **Fast Monochrome TUI (`ratatui` + `crossterm`)** — sub-millisecond rendering, ~9.7 MiB RSS (`~72.6 MiB` total with `mpv`), inherits your terminal's color palette, includes clickable **`[ ? Help ]`** header button
- **YouTube Music-Focused Search** — queries YouTube Music Songs directly via InnerTube `WEB_REMIX` (no login or account required), with `yt-dlp` fallback
- **Local Library, Saved Tracks & Playlists** — keeps your saved songs, playlists, and playback history strictly local in `$XDG_DATA_HOME/zither`
- **Endless Auto-Radio (`A`) & Up Next Suggestions** — playing a song from search queues only that track and automatically loads YouTube Music `RD` radio continuations; **Suggestions** on Home refreshes to match the currently playing track's YouTube Music "Up Next" feed
- **Live Synced Lyrics (`L`)** — fetches `.lrc` / plain lyrics from `lrclib.net` and highlights active lines synced to playback
- **Loudness Normalization (`N`)** — live toggle for `mpv`'s `dynaudnorm` filter, persisted across restarts alongside Shuffle, Repeat, and Auto-Radio
- **Full Mouse & Scroll Support** — scroll lists, click to select/play in Home/Tracks/Queue/Playlists, and click the progress bar to seek
- **Searchable Query History (`R` / `Ctrl+R`) & Local Filter (`Ctrl+F`)** — live-filtered past queries, `↑`/`↓` inline recall, and instant in-list jump filtering
- **Track Queue Management (`Q`)** — enqueue (`e`) or play next (`E`), reorder (`K`/`J` or `[`/`]`), remove (`d`), clear upcoming (`C`), and save as a playlist (`S`)
- **Resilient `mpv` IPC Playback** — resolves `yt-dlp` stream headers, retries stale cached URLs once automatically, and syncs volume (`v` / `m`) with `wpctl`, `pactl`, or `amixer`
- **Built-in MPRIS2 (`org.mpris.MediaPlayer2.zither`)** — pure-Rust D-Bus (`zbus`) metadata (`Title`, `Artist`, `artUrl`, `Seek`) for scrobblers and desktop media widgets
- **Clean Exit Cache Wipe** — removes `$XDG_CACHE_HOME/zither`, temporary `/tmp/zither-*` sockets/files, and in-memory stream caches on exit while preserving user data & `settings.json` in `$XDG_DATA_HOME/zither`

## Requirements
Before installing Zither, install the two runtime dependencies:
- **`yt-dlp`** and **`mpv`** (for streaming and audio playback)
- **Optional:** `wpctl`, `pactl`, or `amixer` for system volume sync, and a D-Bus user session for MPRIS2 media controls

### Install runtime dependencies
Pick your Linux distribution:

**Arch / Manjaro / EndeavourOS:**
```bash
sudo pacman -S yt-dlp mpv
```

**Ubuntu / Debian / Pop!_OS / Mint:**
```bash
sudo apt update && sudo apt install -y mpv yt-dlp
```
*(Note: If your distro's `yt-dlp` package is outdated and playback fails, update it with `pipx install yt-dlp` or download the latest binary from the [yt-dlp releases](https://github.com/yt-dlp/yt-dlp/releases).)*

**Fedora:**
```bash
sudo dnf install -y mpv yt-dlp
```

## Install & Run

### Option A: Download a prebuilt release (easiest — no Rust needed)
Download `zither-linux-x86_64.tar.gz` from the [latest GitHub Release](https://github.com/priyankparan/Zither/releases/latest), extract it, and run `./install.sh`:
```bash
tar -xzf zither-linux-x86_64.tar.gz
cd zither-linux-x86_64
./install.sh
```

Then launch Zither from any terminal:
```bash
zither
```

### Option B: Build from source
Install `git`, a C compiler (`base-devel` / `build-essential` / `gcc`), and Rust (`cargo`):
```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
```

Then clone and run `./install.sh`:
```bash
git clone https://github.com/priyankparan/Zither.git
cd Zither
./install.sh
```

> **Getting `zither: command not found`?**
> Make sure `~/.local/bin` is in your `PATH` by adding this line to `~/.bashrc` or `~/.zshrc`, then restarting your terminal:
> ```bash
> export PATH="$HOME/.local/bin:$PATH"
> ```

### Option C: Install directly with Cargo
```bash
cargo install --git https://github.com/priyankparan/Zither.git
```

### Updating & Uninstalling
- If installed from a release tarball, download the new tarball and run `./install.sh`.
- If built from a cloned repo, run `git pull && ./install.sh`.
- To uninstall:
```bash
./uninstall.sh          # keeps playlists/history in ~/.local/share/zither
./uninstall.sh --purge  # removes everything including user data
```

### CLI Usage
```bash
zither                 # Launch TUI
zither <query|url>     # Launch and search or load a playlist immediately
zither --search <q>    # Launch and search YouTube Music
```

## Keybinds
- `?` — Toggle Help overlay (or click `[ ? Help ]`)
- `/` or `s` — Search YouTube Music or paste playlist URL (`↑`/`↓` recalls past queries)
- `Ctrl+F` — Filter/jump within Tracks, Queue, or Playlists (`Ctrl+N` next match, `Esc` clear)
- `R` or `Ctrl+R` — Open searchable query history modal
- `H` / `t` / `Q` / `P` / `L` — Switch between Home, Tracks, Queue, Playlists, and Lyrics (`Tab` switches panes or toggles Tracks/Queue)
- `j` / `k` or `↑` / `↓` — Move selection
- `Enter` — Play track / activate playlist / launch Mix
- `e` / `E` — Enqueue track at end / insert as Play Next
- `K` / `J` or `[` / `]` — Move queued song up / down (`Shift+↑` / `Shift+↓` also supported)
- `d` / `C` — Remove selected queued song / clear upcoming queue (or delete playlist item in Playlists)
- `b` — Save / unsave track locally
- `c` / `S` / `a` — Create playlist, save queue as playlist, add track to playlist
- `Space` / `n` / `p` / `←` / `→` — Play/Pause, Next, Previous, Seek ±5s
- `v` / `m` / `+` / `-` — Interactive volume slider, Mute toggle, Volume ±5%
- `r` / `l` / `A` / `N` — Toggle Shuffle, Repeat, Auto-Radio, Loudness Normalization
- `q` — Quit & clear all caches
