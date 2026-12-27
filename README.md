# Zither

A fast, lightweight terminal YouTube Music player written in Rust (`ratatui` + `tokio`). Zither compiles to a single **~9 MB binary**, uses minimal memory, requires **zero Python**, and renders cleanly with the terminal's live theme palette and sage-teal accents.

It is a pure TUI command (no `.desktop` launcher is created). It searches YouTube Music via native InnerTube HTTP requests and resolves playable audio streams with `yt-dlp` (`youtube:player_client=visionos`), feeding `mpv` for playback with optional system audio integration, built-in Discord Rich Presence, and MPRIS2 metadata/controls for desktop media widgets and scrobblers.

## Highlights & QoL Features

- **InnerTube Search & `yt-dlp` Stream Resolution** — Searches YouTube Music Songs, Artists, and Albums via InnerTube `WEB_REMIX` and resolves playable audio streams via `yt-dlp` (`youtube:player_client=visionos`), caching resolved streams and temporary audio files with an automatic cache cap (last 15 tracks / ≤ 200 MB). No login or account required.
- **Priority Playback & Instant Cancellation** — Switching tracks immediately aborts any in-flight stream resolution or prefetch task; search generation counters prevent stale search results from overwriting newer queries.
- **Minimalist TUI & Full Mouse Support** — Rounded slate-charcoal panels inheriting the terminal background, clickable top bar, sidebar navigation, search tabs (`1`/`2`/`3`), inline table filtering (`/`), sortable columns (`#`, `title`, `artist`, `time`), and a seekable progress bar.
- **Local Library, History & Session Resume** — Saved tracks (`liked songs`), playback `history`, playlists (with rename and track reorder), settings, and last queue/position (`session.json`, resumed paused on launch) stay strictly local under `$XDG_DATA_HOME/zither`.
- **Quick Mixes & Search History** — Launch curated Quick Mixes (`1`–`5`) directly from Home and revisit or delete past queries with a searchable query history modal (`R` / `Ctrl+R`).
- **Full Queue & Playlist Management** — Enqueue or play next (`e`/`E`), reorder items in the queue or playlists (`K`/`J`, `[`/`]`, or `Shift+↑`/`Shift+↓`), clear upcoming tracks (`C`), create playlists (`c`), save the active queue (`S`), rename playlists (`e`/`r`), and add tracks via the playlist picker (`a`).
- **Auto-Radio, Sleep Timer & Live Lyrics** — Endless `RD` radio continuations (`A`), sleep timer (`z`: `off` → `15m` → `30m` → `60m` → end of track), and synced `.lrc` / plain lyrics via `lrclib.net` with scrolling and line seeking (`L`).
- **System Audio, Offline Mode & Loudness Normalization** — Syncs volume/mute and switches output devices (`D`) via `wpctl`, `pactl`, or `amixer`; toggles offline mode (`[ offline ]`), cycles audio quality (`96 kbps` → `160 kbps` → `best`), and toggles `mpv` loudness normalization (`N`).
- **Built-in Discord Rich Presence & MPRIS2** — Zero-config local-session Discord IPC (`type: 2` Listening, `status_display_type: 2`, cover art from `i.ytimg.com`) plus full `org.mpris.MediaPlayer2.zither` D-Bus controls (`LoopStatus`, `Shuffle`, `Volume`, `SetPosition`) for desktop widgets and scrobblers.
- **Clean Exit** — Saves the session and clears `$XDG_CACHE_HOME/zither` and temporary `/tmp/zither-*` sockets on exit while keeping library data and settings intact.

## Dependencies

- **Required:**
  - [`mpv`](https://mpv.io/) — Audio playback backend
  - [`yt-dlp`](https://github.com/yt-dlp/yt-dlp) — Audio stream resolver (`youtube:player_client=visionos`)
- **Optional:**
  - `wpctl`, `pactl`, or `amixer` — System volume sync and audio output device switching
  - D-Bus user session — MPRIS2 desktop media controls and scrobbling

### Install runtime dependencies

**Arch / Manjaro / EndeavourOS:**
```bash
sudo pacman -S mpv yt-dlp
# Optional system audio tools:
sudo pacman -S libpulse wireplumber
```

**Ubuntu / Debian / Pop!_OS / Mint:**
```bash
sudo apt update && sudo apt install -y mpv yt-dlp
```
> If playback fails due to an outdated distro `yt-dlp` package, install the latest release via `pipx` or the [yt-dlp GitHub releases](https://github.com/yt-dlp/yt-dlp/releases).

**Fedora:**
```bash
sudo dnf install -y mpv yt-dlp
```

**openSUSE:**
```bash
sudo zypper install -y mpv yt-dlp
```

**NixOS:**
Add `mpv` and `yt-dlp` to `environment.systemPackages` (or run inside `nix-shell -p mpv yt-dlp`). The prebuilt release tarball is statically linked with musl and runs directly without extra runtime libraries; locally built dynamically linked binaries require `programs.nix-ld.enable = true`.

**Void Linux / musl:**
```bash
sudo xbps-install -S mpv yt-dlp
```
The prebuilt `zither-linux-x86_64.tar.gz` binary is statically linked against `musl` and runs natively on both glibc and musl distributions.

## Interface Overview

- **Top bar** — Displays the `zither` title and version alongside clickable status toggles:
  - `[ online ]` / `[ offline ]` — Toggle offline mode
  - `[ best ]` — Cycle audio quality preset (`96 kbps` → `160 kbps` → `best`)
  - `[ desktop ]` — Open the audio output device switcher
- **Left sidebar** — Compact navigation panel:
  - `home` — Command and navigation hub with library counts and Quick Mixes
  - `search` — Jump to YouTube Music search (`Ctrl+F`)
  - `library` — `liked songs` and `history`
  - `playlists` — Quick access to saved playlists
  - `devices` — Active audio output device
- **Center panel** — Single rounded panel adapting to the active view (`home` hub, sortable track table for search results / liked songs / history / playlists, `queue`, `playlists` manager, or synced `lyrics`).
- **Now Playing bar** — Bottom transport dock with `|◀  [▶]  ▶|` / `|◀  [⏸]  ▶|` controls, clickable seek progress bar, subtle playing visualizer, `vol`, `shuffle`, 3-state `repeat` (`off` → `repeat` → `repeat¹`), and active sleep timer badge.

## Installation

### Option A: Prebuilt release tarball (Linux x86_64, no Rust required)

The release tarball (`zither-linux-x86_64.tar.gz`) contains a statically linked `x86_64-unknown-linux-musl` binary along with `install.sh`, `uninstall.sh`, and `README.md`:

```bash
curl -LO https://github.com/priyankparan/Zither/releases/latest/download/zither-linux-x86_64.tar.gz
tar -xzf zither-linux-x86_64.tar.gz
cd zither-linux-x86_64
./install.sh
```

### Option B: Build from source with `install.sh`

Requires `git`, a C compiler (`base-devel` / `build-essential` / `gcc`), and Rust (`cargo`):

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
```

```bash
git clone https://github.com/priyankparan/Zither.git
cd Zither
./install.sh
```

### Option C: Install directly with Cargo

```bash
cargo install --git https://github.com/priyankparan/Zither.git
```

### Option D: Manual release build

```bash
cargo build --release
install -m 755 target/release/zither ~/.local/bin/zither
```

> `install.sh` installs only the `zither` CLI binary to `~/.local/bin/zither` (customizable via `PREFIX`) and creates no `.desktop` launcher. If `zither: command not found` appears, add `~/.local/bin` to `PATH`:
> ```bash
> export PATH="$HOME/.local/bin:$PATH"
> ```

## Usage

```bash
zither                 # Launch the TUI
zither <query|url>     # Launch and search YouTube Music or load a playlist URL
zither --search <q>    # Launch directly into a YouTube Music search
```

## Discord Rich Presence & Last.fm

No account info, tokens, API keys, or secrets are ever entered into Zither.

- **Discord Rich Presence** — Built in natively via local Unix socket IPC (`discord-ipc-0..9` under `$XDG_RUNTIME_DIR`, covering both native and Flatpak Vesktop/Discord paths). Displays **"Listening to Zither"** (`type: 2`, `status_display_type: 2`) with track title, artist, cover art fetched by Discord from `https://i.ytimg.com/vi/<id>/hqdefault.jpg`, and live progress timestamps whenever Zither and Discord/Vesktop run in the same local session. Clears automatically on pause, idle, or exit. Set `ZITHER_DISCORD_CLIENT_ID=off` to disable (or pass a custom numeric application ID via `ZITHER_DISCORD_CLIENT_ID` / `$XDG_CONFIG_HOME/zither/discord.json`).
- **Last.fm Scrobbling** — Zither exposes standard MPRIS2 metadata (`org.mpris.MediaPlayer2.zither`) over D-Bus, allowing any MPRIS2-compatible tool such as **mpris-scrobbler** to scrobble directly to Last.fm or ListenBrainz.

## Keybinds

| Key | Action |
| --- | --- |
| `Ctrl+F` | Search YouTube Music or paste a playlist/track URL |
| `/` | Filter the current track list inline |
| `Space` | Play / Pause |
| `n` / `p` | Next track / Previous track |
| `←` / `→` | Seek `-5s` / `+5s` |
| `0` | Replay current track from `00:00` |
| `s` | Toggle shuffle |
| `r` | Cycle repeat (`off` → `all` → `one`) |
| `z` | Cycle sleep timer (`off` → `15m` → `30m` → `60m` → end of track) |
| `D` | Open audio output device switcher |
| `v` | Enter volume mode (`↑`/`↓`, `←`/`→`, `+`/`-` ±5%; `0`–`9` 0%–90%; `f` 100%; `m` mute) |
| `m` / `+` / `-` | Toggle mute / Volume ±5% (system-synced) |
| `j` / `k` or `↑` / `↓` | Move selection down / up (or scroll lyrics / help) |
| `Enter` | Play selected track, open nav item/artist/album/playlist, or seek synced lyric |
| `Tab` | Switch Playlists focus (list ↔ tracks) or cycle Tracks ↔ Queue |
| `1` – `5` (on Home) | Launch Quick Mix 1–5 |
| `1` / `2` / `3` (on Tracks) | Switch between Songs / Artists / Albums tabs |
| `H` / `h` / `t` / `Q` / `P` / `L` | Switch to Home, Tracks, Queue, Playlists, or Lyrics (toggles back from Lyrics) |
| `e` / `E` | Add track to queue / Play next |
| `K` / `J`, `[` / `]`, or `Shift+↑` / `Shift+↓` | Reorder track in queue or playlist tracks |
| `d` / `Delete` | Remove selected item (Queue / Playlists) |
| `C` (on Queue) | Clear upcoming queue |
| `b` | Save / unsave selected or playing track to `liked songs` |
| `c` (on Playlists) / `S` / `a` | Create playlist / Save queue as playlist / Add track to playlist |
| `e` / `r` (in Playlists list) | Rename selected playlist |
| `R` / `Ctrl+R` | Open searchable query history modal (`Ctrl+D`/`Delete` removes entry) |
| `A` / `N` | Toggle auto-radio / Loudness normalization |
| `?` | Toggle help overlay |
| `q` / `Ctrl+C` / `Ctrl+D` | Quit and clear temporary caches |

## Updating

From a prebuilt release tarball, download and extract the latest `zither-linux-x86_64.tar.gz` and re-run `./install.sh`.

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
./uninstall.sh          # Remove binary, old .desktop leftover, cache & stale temp files; keep data/config
./uninstall.sh --purge  # Also remove $XDG_DATA_HOME/zither and $XDG_CONFIG_HOME/zither
```

`uninstall.sh` removes `$PREFIX/bin/zither`, cleans up any legacy `$XDG_DATA_HOME/applications/zither.desktop` file, deletes `$XDG_CACHE_HOME/zither`, and safely removes stale user-owned `$TMPDIR/zither-*` temp files while skipping live `mpv` IPC sockets.
