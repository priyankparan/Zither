"""Curses TUI for Zither."""

from __future__ import annotations

import curses
import math
import random
import re
import threading
import time
from dataclasses import dataclass
from typing import Callable

from zither.library import MIX_SUBTITLES, QUICK_MIXES, LibraryStore, Playlist
from zither.mpris import MprisService
from zither.player import MpvController, PlaybackState
from zither.search import Track, search_tracks

_SPINNER = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"


@dataclass(frozen=True)
class _HomeRow:
    """Represents one row in the Home page list."""

    kind: str  # "header", "mix", "track"
    label: str
    mix_query: str = ""
    track: Track | None = None


_ANSI_RE = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)")


def _sanitize_text(text: str) -> str:
    """Strip ANSI escape sequences and control characters before curses rendering."""
    cleaned = _ANSI_RE.sub("", text)
    out: list[str] = []
    for ch in cleaned:
        code = ord(ch)
        if ch in ("\t", "\n", "\r"):
            out.append(" ")
        elif code < 32 or 127 <= code <= 159:
            continue
        else:
            out.append(ch)
    return "".join(out)


def format_time(seconds: float) -> str:
    """Format seconds into MM:SS or H:MM:SS."""
    if not isinstance(seconds, (int, float)) or not math.isfinite(seconds) or seconds <= 0:
        return "00:00"
    mins, secs = divmod(int(seconds), 60)
    hours, mins = divmod(mins, 60)
    if hours:
        return f"{hours}:{mins:02d}:{secs:02d}"
    return f"{mins:02d}:{secs:02d}"


def truncate(text: str, width: int) -> str:
    """Truncate text cleanly with ellipsis to fit width."""
    if width <= 0:
        return ""
    if len(text) <= width:
        return text
    if width <= 1:
        return text[:width]
    return text[: width - 1] + "…"


class ZitherApp:
    """Main interactive TUI application."""

    def __init__(
        self,
        player: MpvController | None = None,
        search_fn: Callable[[str], list[Track]] = search_tracks,
        library: LibraryStore | None = None,
    ) -> None:
        self.player = player or MpvController()
        self.search_fn = search_fn
        self.library = library or LibraryStore()
        self.tracks: list[Track] = []
        self.view = "home"  # "home" | "tracks" | "playlists"
        self.selected = 1  # first selectable item on Home
        self.scroll = 0
        self.current_index: int | None = None
        self.current_track: Track | None = None
        self.shuffle = False
        self.repeat = False

        self.active_playlist_name: str | None = None
        self.playlist_idx = 0
        self.playlist_track_idx = 0
        self.playlist_focus = "list"  # "list" | "tracks"
        self.prompt_mode: str | None = None  # "create_playlist" | "save_queue" | "add_new_playlist"
        self.prompt_text = ""
        self.add_target: Track | None = None
        self.add_picker_open = False
        self.add_picker_idx = 0

        self.query = ""
        self.input_mode = False
        self.volume_mode = False
        self.show_help = False
        self._help_scroll = 0
        self.searching = False
        self.status_msg = "Select a mix or press / to search YouTube Music"
        self.state = PlaybackState()
        self._was_playing = False
        self._tick = 0
        self._lock = threading.RLock()
        self.mpris = MprisService(
            on_play_pause=self.player.toggle_pause,
            on_next=self.play_next,
            on_prev=self.play_prev,
            on_stop=self.player.stop,
        )

    def _home_rows(self) -> list[_HomeRow]:
        rows: list[_HomeRow] = [_HomeRow(kind="header", label="Quick Mixes")]
        for title, q in QUICK_MIXES:
            rows.append(_HomeRow(kind="mix", label=title, mix_query=q))
        if self.library.saved:
            rows.append(_HomeRow(kind="header", label="Saved Tracks"))
            for t in self.library.saved[:10]:
                rows.append(_HomeRow(kind="track", label=t.title, track=t))
        if self.library.history:
            rows.append(_HomeRow(kind="header", label="Recently Played"))
            for t in self.library.history[:10]:
                rows.append(_HomeRow(kind="track", label=t.title, track=t))
        return rows

    def _move_home_selection(self, delta: int) -> None:
        rows = self._home_rows()
        if not rows:
            return
        idx = self.selected
        for _ in range(len(rows)):
            idx = max(0, min(len(rows) - 1, idx + delta))
            if rows[idx].kind != "header":
                self.selected = idx
                return
            if idx == 0 and delta < 0:
                break

    def start_search(self, query: str) -> None:
        """Run yt-dlp search in a background thread."""
        q = query.strip()
        self.input_mode = False
        if not q or self.searching:
            return
        self.searching = True
        self.status_msg = f"Searching: {q}"

        def _worker() -> None:
            try:
                results = list(self.search_fn(q) or [])
                with self._lock:
                    self.tracks = results
                    self.active_playlist_name = None
                    self.view = "tracks"
                    self.selected = 0
                    self.scroll = 0
                    self.status_msg = f"{len(results)} tracks found" if results else "No results"
            except Exception as exc:
                with self._lock:
                    self.status_msg = f"Search error: {exc}"
            finally:
                with self._lock:
                    self.searching = False

        threading.Thread(target=_worker, daemon=True).start()

    def play_track(self, track: Track, index: int | None = None) -> None:
        """Start playing a Track and record it in history."""
        with self._lock:
            self.current_index = index
            self.current_track = track
            self._was_playing = False
            self.status_msg = f"Loading: {track.title}"
        self.library.record_play(track)
        try:
            self.player.play_track(track)
        except Exception as exc:
            with self._lock:
                self.status_msg = f"Playback error: {exc}"

    def play_index(self, idx: int) -> None:
        """Start playing track at index."""
        with self._lock:
            if not (0 <= idx < len(self.tracks)):
                return
            track = self.tracks[idx]
        self.play_track(track, index=idx)

    def play_next(self) -> None:
        """Advance to next track (supports shuffle and repeat)."""
        with self._lock:
            if not self.tracks:
                return
            if self.repeat and self.current_index is not None:
                idx = self.current_index
            elif self.shuffle:
                idx = random.randrange(len(self.tracks))
            else:
                idx = 0 if self.current_index is None else (self.current_index + 1) % len(self.tracks)
        self.play_index(idx)

    def play_prev(self) -> None:
        """Go to previous track."""
        with self._lock:
            if not self.tracks:
                return
            prv = 0 if self.current_index is None else (self.current_index - 1) % len(self.tracks)
        self.play_index(prv)

    def _set_volume(self, value: int) -> None:
        clamped = max(0, min(100, int(value)))
        res = self.player.set_volume(clamped)
        self.state.volume = res if isinstance(res, int) else clamped
        if self.current_track is None:
            self.status_msg = f"Volume: {self.state.volume}%"

    def _adjust_volume(self, delta: int) -> None:
        res = self.player.add_volume(delta)
        self.state.volume = res if isinstance(res, int) else max(0, min(100, self.state.volume + delta))
        if self.current_track is None:
            self.status_msg = f"Volume: {self.state.volume}%"

    def _toggle_mute(self) -> None:
        res = self.player.toggle_mute()
        self.state.muted = res if isinstance(res, bool) else (not self.state.muted)
        if self.current_track is None:
            self.status_msg = "Muted" if self.state.muted else f"Unmuted ({self.state.volume}%)"

    def _format_volume_slider(self, bar_w: int = 10) -> str:
        vol = max(0, min(100, self.state.volume))
        prefix = "▸ " if self.volume_mode else ""
        if self.state.muted:
            track = "░" * bar_w
            return f"{prefix}MUTE [{track}] {vol:>3d}%"
        pos = min(bar_w - 1, max(0, round((vol / 100.0) * (bar_w - 1)))) if vol > 0 else -1
        if pos < 0:
            track = "─" * bar_w
        else:
            track = "━" * pos + "●" + "─" * (bar_w - pos - 1)
        return f"{prefix}VOL [{track}] {vol:>3d}%"

    def _safe_addstr(self, win: curses.window, y: int, x: int, text: str, attr: int = 0) -> None:
        max_y, max_x = win.getmaxyx()
        if y < 0 or y >= max_y or x < 0 or x >= max_x or not text:
            return
        clipped = truncate(_sanitize_text(text), max_x - x)
        if not clipped:
            return
        try:
            win.addstr(y, x, clipped, attr)
        except curses.error:
            pass

    def _draw_box(
        self,
        win: curses.window,
        y: int,
        x: int,
        h: int,
        w: int,
        title: str = "",
        active: bool = False,
    ) -> None:
        if h < 2 or w < 2:
            return
        border_attr = curses.A_NORMAL if active else curses.A_DIM
        title_attr = curses.A_BOLD if active else (curses.A_BOLD | curses.A_DIM)
        self._safe_addstr(win, y, x, "╭" + "─" * (w - 2) + "╮", border_attr)
        for row in range(y + 1, y + h - 1):
            self._safe_addstr(win, row, x, "│", border_attr)
            self._safe_addstr(win, row, x + w - 1, "│", border_attr)
        self._safe_addstr(win, y + h - 1, x, "╰" + "─" * (w - 2) + "╯", border_attr)
        if title and w > len(title) + 4:
            self._safe_addstr(win, y, x + 2, f" {title} ", title_attr)

    def _render_home_track_panel(
        self,
        stdscr: curses.window,
        y: int,
        x: int,
        h: int,
        w: int,
        title: str,
        items: list[tuple[int, Track]],
        empty_title: str,
        empty_hint: str,
        is_saved_panel: bool = False,
    ) -> None:
        has_focus = any(idx == self.selected for idx, _ in items)
        self._draw_box(stdscr, y, x, h, w, title, active=has_focus)
        inner_h = max(1, h - 2)
        inner_w = max(10, w - 4)
        if not items:
            cy = y + 1 + max(0, (inner_h - 2) // 2)
            self._safe_addstr(stdscr, cy, x + 2, truncate(empty_title, inner_w), curses.A_DIM | curses.A_BOLD)
            if inner_h >= 2:
                self._safe_addstr(stdscr, cy + 1, x + 2, truncate(empty_hint, inner_w), curses.A_DIM)
            return

        sel_pos = next((pos for pos, (idx, _) in enumerate(items) if idx == self.selected), 0)
        scroll = max(0, sel_pos - inner_h + 1) if sel_pos >= inner_h else 0
        dur_w = 6
        art_w = min(20, max(8, inner_w // 4))
        title_w = max(8, inner_w - dur_w - art_w - 8)
        for row_i in range(inner_h):
            pos = scroll + row_i
            if pos >= len(items):
                break
            idx, t = items[pos]
            is_sel = idx == self.selected
            is_cur = self.current_track is not None and self.current_track.id == t.id
            star = "★ " if (is_saved_panel or self.library.is_saved(t)) else "  "
            prefix = "▶ " if is_cur else ("▸ " if is_sel else "  ")
            line = (
                f"{prefix}{star}{truncate(t.title, title_w):<{title_w}}  "
                f"{truncate(t.artist, art_w):<{art_w}}  "
                f"{t.duration_str:>{dur_w - 1}}"
            )
            attr = curses.A_REVERSE | curses.A_BOLD if is_sel else (curses.A_BOLD if is_cur else curses.A_NORMAL)
            self._safe_addstr(stdscr, y + 1 + row_i, x + 2, truncate(line, inner_w), attr)

    def _render_home_wide(self, stdscr: curses.window, top: int, h: int, w: int, rows: list[_HomeRow]) -> None:
        left_w = max(34, min(48, (w * 44) // 100))
        right_x = left_w + 1
        right_w = w - right_x

        hero_h = 6 if h >= 16 else 0
        mixes_top = top + hero_h
        mixes_h = h - hero_h

        if hero_h > 0:
            self._draw_box(stdscr, top, 0, hero_h, left_w, "Home")
            inner_w = max(10, left_w - 4)
            self._safe_addstr(stdscr, top + 1, 2, truncate("♪ Zither  •  Terminal Music Player", inner_w), curses.A_BOLD)
            stats = f"Saved: {len(self.library.saved)}  •  Playlists: {len(self.library.playlists)}  •  History: {len(self.library.history)}"
            self._safe_addstr(stdscr, top + 2, 2, truncate(stats, inner_w), curses.A_NORMAL)
            self._safe_addstr(stdscr, top + 3, 2, truncate("1-5 Mix  •  / Search  •  P Playlists  •  t Tracks", inner_w), curses.A_DIM)
            self._safe_addstr(stdscr, top + 4, 2, truncate("j/k Move  •  Enter Play  •  a Add  •  b Save  •  ? Help", inner_w), curses.A_DIM)

        mix_items = [(idx, r) for idx, r in enumerate(rows) if r.kind == "mix"]
        mix_focused = any(idx == self.selected for idx, _ in mix_items)
        self._draw_box(stdscr, mixes_top, 0, mixes_h, left_w, "Quick Mixes (1-5)", active=mix_focused)
        mix_inner_h = max(1, mixes_h - 2)
        mix_inner_w = max(10, left_w - 4)
        two_line = mix_inner_h >= len(mix_items) * 2
        row_cursor = mixes_top + 1
        for num, (idx, row) in enumerate(mix_items, start=1):
            if row_cursor >= mixes_top + mixes_h - 1:
                break
            is_sel = idx == self.selected
            prefix = "▸ " if is_sel else "  "
            line = f"{prefix}[{num}] {row.label}"
            attr = curses.A_REVERSE | curses.A_BOLD if is_sel else curses.A_BOLD
            self._safe_addstr(stdscr, row_cursor, 2, truncate(line, mix_inner_w), attr)
            row_cursor += 1
            if two_line and row_cursor < mixes_top + mixes_h - 1:
                sub = MIX_SUBTITLES.get(row.label, row.mix_query)
                self._safe_addstr(stdscr, row_cursor, 2, truncate(f"      {sub}", mix_inner_w), curses.A_DIM)
                row_cursor += 1

        saved_limit = min(len(self.library.saved), 10)
        saved_start = 1 + len(QUICK_MIXES) + (1 if self.library.saved else 0)
        saved_items: list[tuple[int, Track]] = []
        for offset in range(saved_limit):
            idx = saved_start + offset
            if idx < len(rows) and rows[idx].track is not None:
                saved_items.append((idx, rows[idx].track))  # type: ignore[arg-type]

        hist_start = saved_start + saved_limit + (1 if self.library.history else 0)
        hist_items: list[tuple[int, Track]] = []
        for offset in range(min(len(self.library.history), 10)):
            idx = hist_start + offset
            if idx < len(rows) and rows[idx].track is not None:
                hist_items.append((idx, rows[idx].track))  # type: ignore[arg-type]

        saved_h = max(5, h // 2)
        hist_h = h - saved_h
        self._render_home_track_panel(
            stdscr,
            top,
            right_x,
            saved_h,
            right_w,
            f"★ Saved Tracks ({len(self.library.saved)})",
            saved_items,
            "No saved tracks yet",
            "Press b on any track to bookmark it here",
            is_saved_panel=True,
        )
        self._render_home_track_panel(
            stdscr,
            top + saved_h,
            right_x,
            hist_h,
            right_w,
            f"↻ Recently Played ({len(self.library.history)})",
            hist_items,
            "No listening history yet",
            "Pick a Quick Mix (1-5) or press / to search",
        )

    def _snap_home_selection(self, rows: list[_HomeRow]) -> None:
        if not rows:
            self.selected = 0
            return
        self.selected = max(0, min(self.selected, len(rows) - 1))
        if rows[self.selected].kind != "header":
            return
        for i in range(self.selected - 1, -1, -1):
            if rows[i].kind != "header":
                self.selected = i
                return
        for i in range(self.selected + 1, len(rows)):
            if rows[i].kind != "header":
                self.selected = i
                return

    def _render_home(self, stdscr: curses.window, top: int, h: int, w: int) -> None:
        rows = self._home_rows()
        self._snap_home_selection(rows)

        if w >= 74 and h >= 12:
            self._render_home_wide(stdscr, top, h, w, rows)
            return

        title = "Home  (1-5: Mix · t: Tracks · /: Search)" if self.tracks else "Home  (1-5: Mix · /: Search)"
        self._draw_box(stdscr, top, 0, h, w, title, active=True)
        inner_h = max(1, h - 2)
        inner_w = max(10, w - 4)

        if self.selected < self.scroll:
            self.scroll = self.selected
        elif self.selected >= self.scroll + inner_h:
            self.scroll = self.selected - inner_h + 1

        mix_num = 0
        for i in range(inner_h):
            idx = self.scroll + i
            if idx >= len(rows):
                break
            row = rows[idx]
            is_sel = idx == self.selected
            if row.kind == "header":
                self._safe_addstr(stdscr, top + 1 + i, 2, truncate(f"── {row.label}", inner_w), curses.A_BOLD | curses.A_DIM)
            elif row.kind == "mix":
                mix_num = idx
                prefix = "▸ " if is_sel else "  "
                line = f"{prefix}[{mix_num}] {row.label}"
                self._safe_addstr(stdscr, top + 1 + i, 2, truncate(line, inner_w), curses.A_REVERSE if is_sel else curses.A_NORMAL)
            elif row.track is not None:
                t = row.track
                star = "★ " if self.library.is_saved(t) else "  "
                prefix = "▸ " if is_sel else "  "
                dur_w = 7
                art_w = min(22, max(10, inner_w // 4))
                title_w = max(10, inner_w - dur_w - art_w - 8)
                line = (
                    f"{prefix}{star}{truncate(t.title, title_w):<{title_w}}  "
                    f"{truncate(t.artist, art_w):<{art_w}}  "
                    f"{t.duration_str:>{dur_w - 2}}"
                )
                self._safe_addstr(stdscr, top + 1 + i, 2, truncate(line, inner_w), curses.A_REVERSE if is_sel else curses.A_NORMAL)

    def _render_tracks(self, stdscr: curses.window, top: int, h: int, w: int) -> None:
        self._draw_box(stdscr, top, 0, h, w, "Tracks  (H: Home · /: Search)")
        inner_h = max(1, h - 2)
        inner_w = max(10, w - 4)

        if not self.tracks:
            self.selected = 0
            self.scroll = 0
            hint = "Searching..." if self.searching else self.status_msg
            self._safe_addstr(stdscr, top + 1, 2, truncate(hint, inner_w), curses.A_DIM)
            return

        self.selected = max(0, min(self.selected, len(self.tracks) - 1))
        if self.selected < self.scroll:
            self.scroll = self.selected
        elif self.selected >= self.scroll + inner_h:
            self.scroll = self.selected - inner_h + 1

        dur_w = 7
        art_w = min(24, max(12, inner_w // 4))
        title_w = max(10, inner_w - dur_w - art_w - 8)
        for i in range(inner_h):
            idx = self.scroll + i
            if idx >= len(self.tracks):
                break
            t = self.tracks[idx]
            is_sel = idx == self.selected
            is_cur = idx == self.current_index
            star = "★ " if self.library.is_saved(t) else "  "
            prefix = "▶ " if is_cur else ("▸ " if is_sel else "  ")
            line = (
                f"{prefix}{star}{truncate(t.title, title_w):<{title_w}}  "
                f"{truncate(t.artist, art_w):<{art_w}}  "
                f"{t.duration_str:>{dur_w - 2}}"
            )
            row_attr = curses.A_REVERSE if is_sel else (curses.A_BOLD if is_cur else curses.A_NORMAL)
            self._safe_addstr(stdscr, top + 1 + i, 2, truncate(line, inner_w), row_attr)

    def _current_playlist(self) -> Playlist | None:
        playlists = self.library.playlists
        if not playlists:
            self.playlist_idx = 0
            self.playlist_track_idx = 0
            return None
        self.playlist_idx = max(0, min(self.playlist_idx, len(playlists) - 1))
        return playlists[self.playlist_idx]

    def _activate_playlist(self, pl: Playlist, track_index: int = 0) -> None:
        """Switch active playback queue to a custom playlist and play if non-empty."""
        with self._lock:
            self.tracks = list(pl.tracks)
            self.active_playlist_name = pl.name
            self.selected = max(0, min(track_index, len(self.tracks) - 1)) if self.tracks else 0
            self.scroll = 0
        if pl.tracks:
            idx = max(0, min(track_index, len(pl.tracks) - 1))
            self.play_index(idx)
            self.status_msg = f"Playlist [{pl.name}]: {pl.tracks[idx].title}"
        else:
            self.status_msg = f"Switched to empty playlist: {pl.name}"

    def _selected_context_track(self) -> Track | None:
        """Return the track currently highlighted or playing for save/add actions."""
        if self.view == "tracks" and 0 <= self.selected < len(self.tracks):
            return self.tracks[self.selected]
        if self.view == "home":
            rows = self._home_rows()
            if 0 <= self.selected < len(rows) and rows[self.selected].track is not None:
                return rows[self.selected].track
        if self.view == "playlists":
            pl = self._current_playlist()
            if pl is not None and 0 <= self.playlist_track_idx < len(pl.tracks):
                return pl.tracks[self.playlist_track_idx]
        return self.current_track

    def _render_playlists_list_pane(
        self,
        stdscr: curses.window,
        y: int,
        x: int,
        h: int,
        w: int,
        active: bool,
    ) -> None:
        playlists = self.library.playlists
        self._draw_box(stdscr, y, x, h, w, f"Playlists ({len(playlists)})", active=active)
        inner_h = max(1, h - 2)
        inner_w = max(10, w - 4)
        if not playlists:
            cy = y + 1 + max(0, (inner_h - 2) // 2)
            self._safe_addstr(stdscr, cy, x + 2, truncate("No custom playlists yet", inner_w), curses.A_BOLD | curses.A_DIM)
            if inner_h >= 2:
                self._safe_addstr(stdscr, cy + 1, x + 2, truncate("Press c to create or S to save queue", inner_w), curses.A_DIM)
            return

        self.playlist_idx = max(0, min(self.playlist_idx, len(playlists) - 1))
        scroll = max(0, self.playlist_idx - inner_h + 1) if self.playlist_idx >= inner_h else 0
        for row_i in range(inner_h):
            idx = scroll + row_i
            if idx >= len(playlists):
                break
            pl = playlists[idx]
            is_sel = idx == self.playlist_idx
            is_active = self.active_playlist_name == pl.name
            prefix = "▸ " if is_sel else "  "
            badge = "● " if is_active else "  "
            count_s = f"({len(pl.tracks)})"
            name_w = max(6, inner_w - len(count_s) - 5)
            line = f"{prefix}{badge}{truncate(pl.name, name_w):<{name_w}} {count_s}"
            attr = curses.A_REVERSE | curses.A_BOLD if (is_sel and active) else (curses.A_BOLD if (is_sel or is_active) else curses.A_NORMAL)
            self._safe_addstr(stdscr, y + 1 + row_i, x + 2, truncate(line, inner_w), attr)

    def _render_playlist_tracks_pane(
        self,
        stdscr: curses.window,
        y: int,
        x: int,
        h: int,
        w: int,
        pl: Playlist | None,
        active: bool,
    ) -> None:
        if pl is None:
            self._draw_box(stdscr, y, x, h, w, "Playlist Tracks", active=active)
            inner_w = max(10, w - 4)
            self._safe_addstr(stdscr, y + 2, x + 2, truncate("Create a playlist with c, or press S to save queue.", inner_w), curses.A_DIM)
            return

        title = f"{pl.name} ({len(pl.tracks)} tracks) · Tab switch · c new · d del"
        self._draw_box(stdscr, y, x, h, w, title, active=active)
        inner_h = max(1, h - 2)
        inner_w = max(10, w - 4)
        if not pl.tracks:
            cy = y + 1 + max(0, (inner_h - 2) // 2)
            self._safe_addstr(stdscr, cy, x + 2, truncate("This playlist is empty", inner_w), curses.A_BOLD | curses.A_DIM)
            if inner_h >= 2:
                self._safe_addstr(stdscr, cy + 1, x + 2, truncate("Press a on any track in Home or Tracks to add it here", inner_w), curses.A_DIM)
            return

        self.playlist_track_idx = max(0, min(self.playlist_track_idx, len(pl.tracks) - 1))
        scroll = max(0, self.playlist_track_idx - inner_h + 1) if self.playlist_track_idx >= inner_h else 0
        dur_w = 7
        art_w = min(22, max(10, inner_w // 4))
        title_w = max(8, inner_w - dur_w - art_w - 8)
        for row_i in range(inner_h):
            idx = scroll + row_i
            if idx >= len(pl.tracks):
                break
            t = pl.tracks[idx]
            is_sel = idx == self.playlist_track_idx
            is_cur = self.current_track is not None and self.current_track.id == t.id
            star = "★ " if self.library.is_saved(t) else "  "
            prefix = "▶ " if is_cur else ("▸ " if is_sel else "  ")
            line = (
                f"{prefix}{star}{truncate(t.title, title_w):<{title_w}}  "
                f"{truncate(t.artist, art_w):<{art_w}}  "
                f"{t.duration_str:>{dur_w - 2}}"
            )
            attr = curses.A_REVERSE | curses.A_BOLD if (is_sel and active) else (curses.A_BOLD if (is_cur or is_sel) else curses.A_NORMAL)
            self._safe_addstr(stdscr, y + 1 + row_i, x + 2, truncate(line, inner_w), attr)

    def _render_playlists(self, stdscr: curses.window, top: int, h: int, w: int) -> None:
        pl = self._current_playlist()
        if w >= 70:
            left_w = max(26, min(38, (w * 36) // 100))
            right_x = left_w + 1
            right_w = w - right_x
            self._render_playlists_list_pane(stdscr, top, 0, h, left_w, active=(self.playlist_focus == "list"))
            self._render_playlist_tracks_pane(stdscr, top, right_x, h, right_w, pl, active=(self.playlist_focus == "tracks"))
        else:
            if self.playlist_focus == "tracks" and pl is not None:
                self._render_playlist_tracks_pane(stdscr, top, 0, h, w, pl, active=True)
            else:
                self._render_playlists_list_pane(stdscr, top, 0, h, w, active=True)

    def _render_prompt_modal(self, stdscr: curses.window, max_y: int, max_x: int) -> None:
        """Render centered text input modal for creating or saving a playlist."""
        titles = {
            "create_playlist": "Create New Playlist",
            "save_queue": f"Save Queue ({len(self.tracks)} tracks) as Playlist",
            "add_new_playlist": "New Playlist Name",
        }
        title = titles.get(self.prompt_mode or "", "Playlist Name")
        mw = min(max(36, max_x - 6), 56)
        mh = 6
        if max_y < mh + 2 or mw < 28:
            return
        top = max(1, (max_y - mh) // 2)
        left = max(1, (max_x - mw) // 2)
        blank = " " * mw
        for r in range(top, top + mh):
            self._safe_addstr(stdscr, r, left, blank, curses.A_NORMAL)
        self._draw_box(stdscr, top, left, mh, mw, title, active=True)
        inner_w = mw - 4
        self._safe_addstr(stdscr, top + 1, left + 2, truncate("Name:", inner_w), curses.A_DIM)
        self._safe_addstr(stdscr, top + 2, left + 2, truncate(f"› {self.prompt_text}▏", inner_w), curses.A_BOLD)
        self._safe_addstr(stdscr, top + 4, left + 2, truncate("Enter confirm · Ctrl+U clear · Esc cancel", inner_w), curses.A_DIM)

    def _render_add_picker_modal(self, stdscr: curses.window, max_y: int, max_x: int) -> None:
        """Render centered modal to add the selected track to a custom playlist."""
        playlists = self.library.playlists
        items = [f"{pl.name} ({len(pl.tracks)})" for pl in playlists] + ["+ Create new playlist..."]
        mw = min(max(38, max_x - 6), 58)
        mh = min(max_y - 2, len(items) + 5)
        if mh < 7 or mw < 30:
            return
        top = max(1, (max_y - mh) // 2)
        left = max(1, (max_x - mw) // 2)
        blank = " " * mw
        for r in range(top, top + mh):
            self._safe_addstr(stdscr, r, left, blank, curses.A_NORMAL)
        self._draw_box(stdscr, top, left, mh, mw, "Add Track to Playlist", active=True)
        inner_w = mw - 4
        track_label = f"♪ {self.add_target.title}" if self.add_target else ""
        self._safe_addstr(stdscr, top + 1, left + 2, truncate(track_label, inner_w), curses.A_DIM)

        list_h = max(1, mh - 4)
        self.add_picker_idx = max(0, min(self.add_picker_idx, len(items) - 1))
        scroll = max(0, self.add_picker_idx - list_h + 1) if self.add_picker_idx >= list_h else 0
        for i in range(list_h):
            idx = scroll + i
            if idx >= len(items):
                break
            is_sel = idx == self.add_picker_idx
            prefix = "▸ " if is_sel else "  "
            attr = curses.A_REVERSE | curses.A_BOLD if is_sel else curses.A_NORMAL
            self._safe_addstr(stdscr, top + 2 + i, left + 2, truncate(f"{prefix}{items[idx]}", inner_w), attr)
        self._safe_addstr(stdscr, top + mh - 2, left + 2, truncate("j/k move · Enter add · Esc cancel", inner_w), curses.A_DIM)

    def _render_help_modal(self, stdscr: curses.window, max_y: int, max_x: int) -> None:
        """Render a centered popup modal displaying all keyboard shortcuts."""
        entries: list[tuple[str, str]] = [
            ("SECTION", "Navigation & Views"),
            ("j / k  or  ↑ / ↓", "Move selection up / down"),
            ("Enter", "Play track / switch playlist / launch Mix"),
            ("1 – 5", "Open Quick Mix 1–5 from Home"),
            ("H / h", "Go to Home dashboard"),
            ("t", "Go to Tracks results view"),
            ("P", "Open Playlists manager"),
            ("b", "Save / unsave selected or playing track"),
            ("SECTION", "Playlists"),
            ("c / S", "Create playlist / save queue as playlist"),
            ("a / d", "Add track to playlist / delete item"),
            ("Tab", "Switch focus between Playlists & Tracks"),
            ("SECTION", "Search"),
            ("/  or  s", "Search YouTube Music or playlist URL"),
            ("Ctrl+U  /  Esc", "Clear search text / cancel typing"),
            ("SECTION", "Playback & System Volume"),
            ("Space", "Play / Pause"),
            ("n / p", "Next / Previous track"),
            ("← / →", "Seek -5s / +5s"),
            ("v", "Focus interactive volume slider"),
            ("m", "Toggle mute / unmute (system-synced)"),
            ("+ / -", "Volume +5% / -5% (system-synced)"),
            ("r / l", "Toggle Shuffle / Repeat"),
            ("SECTION", "General"),
            ("?", "Toggle this help modal"),
            ("q", "Quit Zither"),
        ]

        mw = min(max(44, max_x - 6), 66)
        mh = min(max_y - 2, len(entries) + 4)
        if mh < 8 or mw < 36:
            return
        top = max(1, (max_y - mh) // 2)
        left = max(1, (max_x - mw) // 2)

        blank = " " * mw
        for r in range(top, top + mh):
            self._safe_addstr(stdscr, r, left, blank, curses.A_NORMAL)

        self._draw_box(stdscr, top, left, mh, mw, "Help — Keyboard Shortcuts", active=True)

        inner_h = mh - 3
        inner_w = mw - 4
        max_scroll = max(0, len(entries) - inner_h)
        self._help_scroll = max(0, min(self._help_scroll, max_scroll))
        key_w = min(18, max(12, inner_w // 3))
        desc_w = max(10, inner_w - key_w - 2)

        for i in range(inner_h):
            idx = self._help_scroll + i
            if idx >= len(entries):
                break
            key, desc = entries[idx]
            y = top + 1 + i
            if key == "SECTION":
                self._safe_addstr(stdscr, y, left + 2, truncate(f"── {desc}", inner_w), curses.A_BOLD | curses.A_DIM)
            else:
                self._safe_addstr(stdscr, y, left + 2, f"{truncate(key, key_w):<{key_w}}", curses.A_BOLD)
                self._safe_addstr(stdscr, y, left + 2 + key_w + 2, truncate(desc, desc_w), curses.A_NORMAL)

        footer = "j/k scroll · ?, Esc, or Enter to close" if max_scroll > 0 else "Press ?, Esc, or Enter to close"
        self._safe_addstr(stdscr, top + mh - 2, left + 2, truncate(footer, inner_w), curses.A_DIM)

    def render(self, stdscr: curses.window) -> None:
        """Render the full TUI frame."""
        stdscr.erase()
        max_y, max_x = stdscr.getmaxyx()
        if max_y < 10 or max_x < 40:
            self._safe_addstr(stdscr, 0, 0, "Terminal too small")
            stdscr.refresh()
            return

        with self._lock:
            spinner = _SPINNER[self._tick % len(_SPINNER)] if self.searching else "♪"
            left_hdr = f" {spinner}  Zither"
            if self.active_playlist_name:
                left_hdr += f"  [{self.active_playlist_name}]"
            flags = [self.view.upper()]
            if self.shuffle:
                flags.append("SHUF")
            if self.repeat:
                flags.append("REP")
            if self.state.muted:
                flags.append("MUTE")
            if self.state.system_synced:
                flags.append("SYS")
            if self.volume_mode:
                flags.append("VOL")
            right_hdr = f"[{' · '.join(flags)}] · ? help "
            self._safe_addstr(stdscr, 0, 0, truncate(left_hdr, max_x - len(right_hdr) - 1), curses.A_BOLD)
            self._safe_addstr(stdscr, 0, max_x - len(right_hdr) - 1, right_hdr, curses.A_DIM)

            self._draw_box(stdscr, 1, 0, 3, max_x, "Search" + (" (typing — Enter to submit, Esc to cancel)" if self.input_mode else ""), active=self.input_mode)
            prompt = f" ›  {self.query}"
            if self.input_mode:
                prompt += "▏"
            elif not self.query:
                prompt = " ›  Press / or s to search YouTube Music or paste a playlist URL..."
            attr = curses.A_NORMAL if self.input_mode else curses.A_DIM
            self._safe_addstr(stdscr, 2, 1, truncate(prompt, max_x - 3), attr)

            list_top = 4
            list_h = max_y - 8
            if self.view == "home":
                self._render_home(stdscr, list_top, list_h, max_x)
            elif self.view == "playlists":
                self._render_playlists(stdscr, list_top, list_h, max_x)
            else:
                self._render_tracks(stdscr, list_top, list_h, max_x)

            np_top = max_y - 4
            np_title = (
                "Now Playing · Volume Slider (←/→ adjust · 0-9 preset · m mute · Esc/v done)"
                if self.volume_mode
                else "Now Playing"
            )
            self._draw_box(stdscr, np_top, 0, 4, max_x, np_title, active=(self.current_track is not None or self.volume_mode))
            vol_s = self._format_volume_slider(10 if max_x >= 68 else 6)
            vol_attr = curses.A_REVERSE | curses.A_BOLD if self.volume_mode else (curses.A_BOLD if self.state.muted else curses.A_NORMAL)
            if self.current_track:
                icon = "⏸" if self.state.paused else "▶"
                np_line = f"{icon} {self.current_track.title} — {self.current_track.artist}"
                self._safe_addstr(stdscr, np_top + 1, 2, truncate(np_line, max_x - 4), curses.A_BOLD)
                pos_s = format_time(self.state.position)
                dur_s = format_time(self.state.duration or (self.current_track.duration or 0))
                bar_w = max(6, max_x - len(pos_s) - len(dur_s) - len(vol_s) - 10)
                dur_val = self.state.duration
                pos_val = self.state.position
                if (
                    isinstance(dur_val, (int, float))
                    and isinstance(pos_val, (int, float))
                    and math.isfinite(dur_val)
                    and math.isfinite(pos_val)
                    and dur_val > 0
                ):
                    ratio = max(0.0, min(1.0, pos_val / dur_val))
                else:
                    ratio = 0.0
                filled = int(bar_w * ratio)
                bar = "━" * filled + "─" * (bar_w - filled)
                prog_prefix = f"{pos_s} {bar} {dur_s}   "
                self._safe_addstr(stdscr, np_top + 2, 2, truncate(prog_prefix, max(0, max_x - len(vol_s) - 5)))
                vol_x = max(2, max_x - len(vol_s) - 2)
                self._safe_addstr(stdscr, np_top + 2, vol_x, vol_s, vol_attr)
            else:
                avail_status = max(10, max_x - len(vol_s) - 6)
                self._safe_addstr(stdscr, np_top + 1, 2, truncate(self.status_msg, avail_status), curses.A_DIM)
                vol_x = max(2, max_x - len(vol_s) - 2)
                self._safe_addstr(stdscr, np_top + 1, vol_x, vol_s, vol_attr)
                if self.volume_mode:
                    keys = "←/→ or -/+ volume · 0-9 preset · f 100% · m mute · Enter/Esc/v exit slider"
                elif self.view == "playlists":
                    keys = "c create · S save queue · a add · d delete · Tab pane · Enter switch/play · H home · q quit"
                else:
                    keys = "? help · 1-5 mix · / search · P playlists · a add · v vol · m mute · q quit"
                self._safe_addstr(stdscr, np_top + 2, 2, truncate(keys, max_x - 4), curses.A_DIM)

            if self.show_help:
                self._render_help_modal(stdscr, max_y, max_x)
            elif self.add_picker_open:
                self._render_add_picker_modal(stdscr, max_y, max_x)
            elif self.prompt_mode is not None:
                self._render_prompt_modal(stdscr, max_y, max_x)

        stdscr.refresh()

    def _submit_prompt(self) -> None:
        name = self.prompt_text.strip()
        mode = self.prompt_mode
        self.prompt_mode = None
        self.prompt_text = ""
        if not name:
            return
        if mode == "create_playlist":
            pl = self.library.create_playlist(name)
            self.playlist_idx = next(
                (i for i, p in enumerate(self.library.playlists) if p.name == pl.name),
                0,
            )
            self.playlist_track_idx = 0
            self.status_msg = f"Created playlist: {pl.name}"
        elif mode == "save_queue":
            pl = self.library.save_playlist(name, self.tracks)
            self.active_playlist_name = pl.name
            self.playlist_idx = next(
                (i for i, p in enumerate(self.library.playlists) if p.name == pl.name),
                0,
            )
            self.playlist_track_idx = 0
            self.status_msg = f"Saved {len(pl.tracks)} tracks to playlist: {pl.name}"
        elif mode == "add_new_playlist" and self.add_target is not None:
            pl = self.library.create_playlist(name, [self.add_target])
            self.status_msg = f"Added to new playlist: {pl.name}"
            self.add_target = None

    def handle_key(self, ch: int) -> bool:
        """Process a keypress; return False to quit."""
        with self._lock:
            return self._handle_key_locked(ch)

    def _handle_key_locked(self, ch: int) -> bool:
        if ch in (-1, curses.KEY_RESIZE):
            return True
        if self.input_mode:
            if ch in (10, 13, curses.KEY_ENTER):
                self.start_search(self.query)
            elif ch == 27:
                self.input_mode = False
            elif ch == 21:  # Ctrl+U
                self.query = ""
            elif ch in (curses.KEY_BACKSPACE, 127, 8):
                self.query = self.query[:-1]
            elif 32 <= ch <= 126:
                self.query += chr(ch)
            return True

        if self.prompt_mode is not None:
            if ch in (10, 13, curses.KEY_ENTER):
                self._submit_prompt()
            elif ch == 27:
                self.prompt_mode = None
                self.prompt_text = ""
                self.add_target = None
            elif ch == 21:  # Ctrl+U
                self.prompt_text = ""
            elif ch in (curses.KEY_BACKSPACE, 127, 8):
                self.prompt_text = self.prompt_text[:-1]
            elif 32 <= ch <= 126:
                self.prompt_text += chr(ch)
            return True

        if ch in (3, 4):
            return False
        if self.show_help:
            if ch in (ord("?"), 27, 10, 13, curses.KEY_ENTER, ord("q"), ord(" ")):
                self.show_help = False
            elif ch in (curses.KEY_DOWN, ord("j")):
                self._help_scroll += 1
            elif ch in (curses.KEY_UP, ord("k")):
                self._help_scroll = max(0, self._help_scroll - 1)
            return True

        if self.add_picker_open:
            total = len(self.library.playlists) + 1
            if ch in (27, ord("q"), ord("a")):
                self.add_picker_open = False
                self.add_target = None
            elif ch in (curses.KEY_DOWN, ord("j")):
                self.add_picker_idx = min(total - 1, self.add_picker_idx + 1)
            elif ch in (curses.KEY_UP, ord("k")):
                self.add_picker_idx = max(0, self.add_picker_idx - 1)
            elif ch in (10, 13, curses.KEY_ENTER):
                self.add_picker_open = False
                if self.add_picker_idx < len(self.library.playlists) and self.add_target is not None:
                    pl = self.library.playlists[self.add_picker_idx]
                    added = self.library.add_to_playlist(pl.name, self.add_target)
                    self.status_msg = (
                        f"Added to {pl.name}: {self.add_target.title}"
                        if added
                        else f"Already in {pl.name}: {self.add_target.title}"
                    )
                    self.add_target = None
                elif self.add_target is not None:
                    self.prompt_mode = "add_new_playlist"
                    self.prompt_text = ""
            return True

        if ch == ord("q"):
            return False
        if ch == ord("?"):
            self._help_scroll = 0
            self.show_help = True
            return True

        if self.volume_mode:
            if ch in (27, 10, 13, curses.KEY_ENTER, ord("v")):
                self.volume_mode = False
            elif ch in (curses.KEY_LEFT, ord("h"), ord("-"), ord("_"), curses.KEY_DOWN, ord("j")):
                self._adjust_volume(-5)
            elif ch in (curses.KEY_RIGHT, ord("l"), ord("+"), ord("="), curses.KEY_UP, ord("k")):
                self._adjust_volume(5)
            elif ord("0") <= ch <= ord("9"):
                self._set_volume((ch - ord("0")) * 10)
            elif ch in (ord("f"), ord("F")):
                self._set_volume(100)
            elif ch == ord("m"):
                self._toggle_mute()
            elif ch == ord(" "):
                self.player.toggle_pause()
            return True

        if ch in (ord("/"), ord("s")):
            self.input_mode = True
        elif ch == ord("v"):
            self.volume_mode = True
        elif ch == ord("m"):
            self._toggle_mute()
        elif ch in (ord("h"), ord("H")):
            with self._lock:
                self.view = "home"
                self.selected = 1
                self.scroll = 0
        elif ch == ord("P"):
            with self._lock:
                self.view = "playlists"
                self.playlist_focus = "list"
        elif ch == ord("t"):
            with self._lock:
                if self.tracks:
                    self.view = "tracks"
                    self.selected = min(self.selected, len(self.tracks) - 1)
                    self.scroll = 0
        elif ch == 9:  # Tab
            with self._lock:
                if self.view == "playlists":
                    if self.library.playlists:
                        self.playlist_focus = "tracks" if self.playlist_focus == "list" else "list"
                elif self.tracks:
                    self.view = "tracks"
                    self.selected = min(self.selected, len(self.tracks) - 1)
                    self.scroll = 0
                else:
                    self.view = "playlists"
                    self.playlist_focus = "list"
        elif ch == ord("c") and self.view == "playlists":
            self.prompt_mode = "create_playlist"
            self.prompt_text = ""
        elif ch == ord("S"):
            if self.tracks:
                self.prompt_mode = "save_queue"
                self.prompt_text = ""
            else:
                self.status_msg = "No active tracks in queue to save"
        elif ch == ord("a"):
            target = self._selected_context_track()
            if target is not None:
                self.add_target = target
                self.add_picker_idx = 0
                self.add_picker_open = True
            else:
                self.status_msg = "Select or play a track first to add to a playlist"
        elif ch == ord("d") and self.view == "playlists":
            pl = self._current_playlist()
            if pl is not None:
                if self.playlist_focus == "tracks" and 0 <= self.playlist_track_idx < len(pl.tracks):
                    removed_t = pl.tracks[self.playlist_track_idx]
                    self.library.remove_from_playlist(pl.name, removed_t.id)
                    self.playlist_track_idx = max(0, min(self.playlist_track_idx, len(pl.tracks) - 1))
                    self.status_msg = f"Removed from {pl.name}: {removed_t.title}"
                elif self.playlist_focus == "list":
                    name = pl.name
                    self.library.delete_playlist(name)
                    if self.active_playlist_name == name:
                        self.active_playlist_name = None
                    self.playlist_idx = max(0, min(self.playlist_idx, len(self.library.playlists) - 1))
                    self.playlist_track_idx = 0
                    self.status_msg = f"Deleted playlist: {name}"
        elif ch == 27 and self.view == "playlists" and self.playlist_focus == "tracks":
            self.playlist_focus = "list"
        elif ch == ord("b"):
            target = self._selected_context_track()
            if target is not None:
                saved = self.library.toggle_saved(target)
                self.status_msg = f"{'Saved' if saved else 'Removed'}: {target.title}"
                if self.view == "home":
                    self._snap_home_selection(self._home_rows())
        elif ch in (curses.KEY_DOWN, ord("j")):
            if self.view == "home":
                self._move_home_selection(1)
            elif self.view == "playlists":
                pl = self._current_playlist()
                if self.playlist_focus == "list" and self.library.playlists:
                    self.playlist_idx = min(len(self.library.playlists) - 1, self.playlist_idx + 1)
                    self.playlist_track_idx = 0
                elif self.playlist_focus == "tracks" and pl is not None and pl.tracks:
                    self.playlist_track_idx = min(len(pl.tracks) - 1, self.playlist_track_idx + 1)
            elif self.tracks:
                self.selected = min(len(self.tracks) - 1, self.selected + 1)
        elif ch in (curses.KEY_UP, ord("k")):
            if self.view == "home":
                self._move_home_selection(-1)
            elif self.view == "playlists":
                pl = self._current_playlist()
                if self.playlist_focus == "list" and self.library.playlists:
                    self.playlist_idx = max(0, min(len(self.library.playlists) - 1, self.playlist_idx - 1))
                    self.playlist_track_idx = 0
                elif self.playlist_focus == "tracks" and pl is not None and pl.tracks:
                    self.playlist_track_idx = max(0, min(len(pl.tracks) - 1, self.playlist_track_idx - 1))
            elif self.tracks:
                self.selected = max(0, min(len(self.tracks) - 1, self.selected - 1))
        elif ch in (10, 13, curses.KEY_ENTER):
            if self.view == "home":
                rows = self._home_rows()
                if 0 <= self.selected < len(rows):
                    row = rows[self.selected]
                    if row.kind == "mix":
                        self.query = row.mix_query
                        self.start_search(row.mix_query)
                    elif row.track is not None:
                        self.play_track(row.track)
            elif self.view == "playlists":
                pl = self._current_playlist()
                if pl is not None:
                    idx = self.playlist_track_idx if self.playlist_focus == "tracks" else 0
                    self._activate_playlist(pl, track_index=idx)
                    if pl.tracks:
                        self.playlist_focus = "tracks"
            elif self.tracks:
                self.play_index(self.selected)
        elif ch == ord(" "):
            self.player.toggle_pause()
        elif ch == ord("n"):
            self.play_next()
        elif ch == ord("p"):
            self.play_prev()
        elif ch == curses.KEY_RIGHT:
            self.player.seek(5)
        elif ch == curses.KEY_LEFT:
            self.player.seek(-5)
        elif ch in (ord("+"), ord("=")):
            self._adjust_volume(5)
        elif ch in (ord("-"), ord("_")):
            self._adjust_volume(-5)
        elif ch in (ord("1"), ord("2"), ord("3"), ord("4"), ord("5")) and self.view == "home":
            idx = ch - ord("1")
            if 0 <= idx < len(QUICK_MIXES):
                _, mix_query = QUICK_MIXES[idx]
                self.query = mix_query
                self.start_search(mix_query)
        elif ch == ord("r"):
            self.shuffle = not self.shuffle
        elif ch == ord("l"):
            self.repeat = not self.repeat
        return True

    def run(self, stdscr: curses.window) -> None:
        """Run the event/render loop."""
        curses.curs_set(0)
        curses.use_default_colors()
        stdscr.timeout(120)
        try:
            self.player.start()
        except Exception as exc:
            self.status_msg = f"{exc} (browse/search only)"
        self.mpris.start()
        try:
            while True:
                self._tick += 1
                self.state = self.player.get_state()
                self.mpris.update(
                    self.current_track,
                    self.state.paused,
                    self.state.idle,
                    self.state.position,
                    self.state.duration,
                )
                if not self.state.idle and self.state.duration > 0:
                    self._was_playing = True
                elif self._was_playing and self.state.idle and self.current_track is not None:
                    self._was_playing = False
                    self.play_next()

                self.render(stdscr)
                if not self.handle_key(stdscr.getch()):
                    break
                time.sleep(0.01)
        finally:
            self.mpris.stop()
            self.player.stop()


def main() -> None:
    """Entrypoint for Zither TUI."""
    app = ZitherApp()
    curses.wrapper(app.run)
