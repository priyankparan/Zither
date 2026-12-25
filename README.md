# Zither

A fast, lightweight terminal YouTube Music player written in Rust (`ratatui` + `tokio`). Zither compiles to a single **~9 MB binary**, uses minimal memory, requires **zero Python**, and renders cleanly with your terminal's live theme palette and sage-teal accents.

It streams audio directly from YouTube Music via native InnerTube HTTP requests—resolving tracks in **~0.6s**—with `mpv` for playback, optional system audio integration, and built-in MPRIS2 metadata for desktop media widgets and scrobblers.

## Highlights

- **Native InnerTube Playback** — Searches YouTube Music Songs via InnerTube `WEB_REMIX` and resolves playable audio streams directly via InnerTube `IOS` (`/youtubei/v1/player`), caching stream URLs for 4 hours. No login, account, or Python runtime required.
- **Priority Playback & Instant Cancellation** — Switching tracks immediately aborts any in-flight stream resolution or prefetch task so the selected track always takes top priority.
- **Minimalist TUI & Full Mouse Support** — Rounded slate-charcoal panels that inherit your terminal background, clickable top bar and sidebar navigation, inline table filtering, sortable columns (`#`, `title`, `artist`, `time`), and a seekable progress bar.
- **Local Library & History** — Saved tracks (`liked songs`), playback `history`, playlists, and settings stay strictly local under `$XDG_DATA_HOME/zither`.
- **Auto-Radio, Queue & Live Lyrics** — Endless `RD` radio continuations (`A`), full queue management (`Q`), and synced `.lrc` / plain lyrics via `lrclib.net` (`L`).
- **System Audio & MPRIS2** — Syncs volume/mute and switches output devices via `wpctl`, `pactl`, or `amixer`, exposes `org.mpris.MediaPlayer2.zither` over D-Bus (`zbus`), and toggles `mpv` loudness normalization (`N`).
- **Clean Exit** — Clears `$XDG_CACHE_HOME/zither` and temporary `/tmp/zither-*` sockets on exit while keeping your library and settings intact.

## Dependencies

- **Required:**
  - [`mpv`](https://mpv.io/) — Audio playback backend
- **Optional:**
  - `yt-dlp` — Fallback stream resolver only (primary playback uses native InnerTube `IOS` HTTP requests, keeping RAM usage low and avoiding a Python dependency)
  - `wpctl`, `pactl`, or `amixer` — System volume sync and audio output device switching
  - D-Bus user session — MPRIS2 desktop media controls and scrobbling

### Install runtime dependencies

**Arch / Manjaro / EndeavourOS:**
```bash
sudo pacman -S mpv
# Optional fallback & system audio tools:
sudo pacman -S yt-dlp libpulse wireplumber
```

**Ubuntu / Debian / Pop!_OS / Mint:**
```bash
sudo apt update && sudo apt install -y mpv
# Optional fallback:
sudo apt install -y yt-dlp
```

**Fedora:**
```bash
sudo dnf install -y mpv
# Optional fallback:
sudo dnf install -y yt-dlp
```

## Interface Overview

- **Top bar** — Displays the `zither` title and version alongside clickable status toggles:
  - `[ online ]` / `[ offline ]` — Toggle offline mode
  - `[ best ]` — Cycle audio quality preset (`96 kbps` → `160 kbps` → `best`)
  - `[ desktop ]` — Open the audio output device switcher
- **Left sidebar** — Compact navigation panel:
  - `home` — Command and navigation hub with library counts and keybind quick-reference
  - `search` — Jump to YouTube Music search (`Ctrl+F`)
  - `library` — `liked songs` and `history`
  - `playlists` — Quick access to your saved playlists
  - `devices` — Active audio output device
- **Center panel** — Single rounded panel adapting to the active view (`home` command hub, sortable track table for search results / liked songs / history / playlists, `queue`, `playlists` manager, or synced `lyrics`).
- **Now Playing bar** — Bottom transport dock with `|◀  [▶]  ▶|` / `|◀  [⏸]  ▶|` controls, clickable seek progress bar, subtle playing visualizer, `vol`, `shuffle`, and 3-state `repeat` (`off` → `repeat` → `repeat¹`).

## Installation

### Option A: Build from source with `install.sh` (Recommended)

Install `git`, a C compiler (`base-devel` / `build-essential` / `gcc`), and Rust (`cargo`):

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
```

Clone the repository and run the installer:

```bash
git clone https://github.com/priyankparan/Zither.git
cd Zither
./install.sh
```

### Option B: Install directly with Cargo

```bash
cargo install --git https://github.com/priyankparan/Zither.git
```

### Option C: Manual release build

```bash
cargo build --release
install -m 755 target/release/zither ~/.local/bin/zither
```

> If `zither: command not found` appears, add `~/.local/bin` to your `PATH`:
> ```bash
> export PATH="$HOME/.local/bin:$PATH"
> ```

## Usage

```bash
zither                 # Launch the TUI
zither <query|url>     # Launch and search YouTube Music or load a playlist URL
zither --search <q>    # Launch directly into a YouTube Music search
```

## Keybinds

| Key | Action |
| --- | --- |
| `Ctrl+F` | Search YouTube Music or paste a playlist/track URL |
| `/` | Filter the current track list inline |
| `Space` | Play / Pause |
| `n` / `p` | Next track / Previous track |
| `←` / `→` | Seek `-5s` / `+5s` |
| `s` | Toggle shuffle |
| `r` | Cycle repeat (`off` → `one` → `all`) |
| `0` | Replay current track from `00:00` |
| `v` | Enter volume mode (`↑`/`↓` or `←`/`→` adjust ±5%) |
| `m` / `+` / `-` | Toggle mute / Volume ±5% (system-synced) |
| `j` / `k` or `↑` / `↓` | Move selection down / up |
| `Enter` | Play selected track or open selected playlist |
| `H` / `t` / `Q` / `P` / `L` | Switch to Home, Tracks, Queue, Playlists, or Lyrics |
| `e` / `E` | Add track to queue / play next |
| `K` / `J` or `[` / `]` | Reorder track in queue |
| `d` / `C` | Remove selected item / clear upcoming queue |
| `b` | Save / unsave track to `liked songs` |
| `c` / `S` / `a` | Create playlist / save queue as playlist / add track to playlist |
| `R` / `Ctrl+R` | Open searchable query history modal |
| `A` / `N` | Toggle auto-radio / loudness normalization |
| `?` | Toggle help overlay |
| `q` | Quit and clear temporary caches |

## Updating

From a cloned repository:

```bash
git pull && ./install.sh
```

Or if installed via `cargo install`:

```bash
cargo install --git https://github.com/priyankparan/Zither.git --force
```

## Uninstalling

```bash
./uninstall.sh          # Remove binary, keep library/settings in ~/.local/share/zither
./uninstall.sh --purge  # Remove binary and all local Zither data
```
