"""Curses TUI for Zither."""

from __future__ import annotations

import curses
import random
import threading
import time
from dataclasses import dataclass
from typing import Callable

from zither.library import QUICK_MIXES, LibraryStore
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


def format_time(seconds: float) -> str:
    """Format seconds into MM:SS or H:MM:SS."""
    if seconds <= 0:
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
        self.view = "home"  # "home" | "tracks"
        self.selected = 1  # first selectable item on Home
        self.scroll = 0
        self.current_index: int | None = None
        self.current_track: Track | None = None
        self.shuffle = False
        self.repeat = False

        self.query = ""
        self.input_mode = False
        self.searching = False
        self.status_msg = "Select a mix or press / to search YouTube Music"
        self.state = PlaybackState()
        self._was_playing = False
        self._tick = 0
        self._lock = threading.Lock()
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
        if not q or self.searching:
            return
        self.searching = True
        self.input_mode = False
        self.status_msg = f"Searching: {q}"

        def _worker() -> None:
            try:
                results = self.search_fn(q)
                with self._lock:
                    self.tracks = results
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
        self.current_index = index
        self.current_track = track
        self._was_playing = False
        self.status_msg = f"Loading: {track.title}"
        self.library.record_play(track)
        self.player.play_track(track)

    def play_index(self, idx: int) -> None:
        """Start playing track at index."""
        if 0 <= idx < len(self.tracks):
            self.play_track(self.tracks[idx], index=idx)

    def play_next(self) -> None:
        """Advance to next track (supports shuffle and repeat)."""
        if not self.tracks:
            return
        if self.repeat and self.current_index is not None:
            self.play_index(self.current_index)
            return
        if self.shuffle:
            self.play_index(random.randrange(len(self.tracks)))
            return
        nxt = 0 if self.current_index is None else (self.current_index + 1) % len(self.tracks)
        self.play_index(nxt)

    def play_prev(self) -> None:
        """Go to previous track."""
        if not self.tracks:
            return
        prv = 0 if self.current_index is None else (self.current_index - 1) % len(self.tracks)
        self.play_index(prv)

    def _draw_box(self, win: curses.window, y: int, x: int, h: int, w: int, title: str = "") -> None:
        if h < 2 or w < 2:
            return
        win.attron(curses.A_DIM)
        win.addstr(y, x, "╭" + "─" * (w - 2) + "╮")
        for row in range(y + 1, y + h - 1):
            win.addstr(row, x, "│")
            win.addstr(row, x + w - 1, "│")
        try:
            win.addstr(y + h - 1, x, "╰" + "─" * (w - 2) + "╯")
        except curses.error:
            pass
        win.attroff(curses.A_DIM)
        if title and w > len(title) + 4:
            win.addstr(y, x + 2, f" {title} ", curses.A_BOLD)

    def _render_home(self, stdscr: curses.window, top: int, h: int, w: int) -> None:
        self._draw_box(stdscr, top, 0, h, w, "Home  (H: Home · /: Search)")
        rows = self._home_rows()
        inner_h = max(1, h - 2)
        inner_w = max(10, w - 4)

        if self.selected >= len(rows):
            self.selected = max(0, len(rows) - 1)
        if self.selected < self.scroll:
            self.scroll = self.selected
        elif self.selected >= self.scroll + inner_h:
            self.scroll = self.selected - inner_h + 1

        for i in range(inner_h):
            idx = self.scroll + i
            if idx >= len(rows):
                break
            row = rows[idx]
            is_sel = idx == self.selected
            if row.kind == "header":
                stdscr.addstr(top + 1 + i, 2, truncate(f"── {row.label}", inner_w), curses.A_BOLD | curses.A_DIM)
            elif row.kind == "mix":
                prefix = "▸ " if is_sel else "  "
                line = f"{prefix}󰐊  {row.label}"
                stdscr.addstr(top + 1 + i, 2, truncate(line, inner_w), curses.A_REVERSE if is_sel else curses.A_NORMAL)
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
                stdscr.addstr(top + 1 + i, 2, truncate(line, inner_w), curses.A_REVERSE if is_sel else curses.A_NORMAL)

    def _render_tracks(self, stdscr: curses.window, top: int, h: int, w: int) -> None:
        self._draw_box(stdscr, top, 0, h, w, "Tracks  (H: Home · /: Search)")
        inner_h = max(1, h - 2)
        inner_w = max(10, w - 4)

        if self.selected < self.scroll:
            self.scroll = self.selected
        elif self.selected >= self.scroll + inner_h:
            self.scroll = self.selected - inner_h + 1

        if not self.tracks:
            hint = "Searching..." if self.searching else self.status_msg
            stdscr.addstr(top + 1, 2, truncate(hint, inner_w), curses.A_DIM)
            return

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
            stdscr.addstr(top + 1 + i, 2, truncate(line, inner_w), row_attr)

    def render(self, stdscr: curses.window) -> None:
        """Render the full TUI frame."""
        stdscr.erase()
        max_y, max_x = stdscr.getmaxyx()
        if max_y < 10 or max_x < 40:
            stdscr.addstr(0, 0, "Terminal too small")
            stdscr.refresh()
            return

        with self._lock:
            spinner = _SPINNER[self._tick % len(_SPINNER)] if self.searching else "󰎈"
            left_hdr = f" {spinner}  Zither"
            flags = []
            if self.shuffle:
                flags.append("SHUF")
            if self.repeat:
                flags.append("REP")
            right_hdr = f"[{' · '.join(flags)}] " if flags else ""
            stdscr.addstr(0, 0, truncate(left_hdr, max_x - len(right_hdr) - 1), curses.A_BOLD)
            if right_hdr:
                stdscr.addstr(0, max_x - len(right_hdr) - 1, right_hdr, curses.A_DIM)

            self._draw_box(stdscr, 1, 0, 3, max_x, "Search" + (" (typing)" if self.input_mode else ""))
            prompt = f"   {self.query}"
            if self.input_mode:
                prompt += "▏"
            elif not self.query:
                prompt = "   Press / or s to search YouTube Music..."
            attr = curses.A_NORMAL if self.input_mode else curses.A_DIM
            stdscr.addstr(2, 1, truncate(prompt, max_x - 3), attr)

            list_top = 4
            list_h = max_y - 8
            if self.view == "home":
                self._render_home(stdscr, list_top, list_h, max_x)
            else:
                self._render_tracks(stdscr, list_top, list_h, max_x)

            np_top = max_y - 4
            self._draw_box(stdscr, np_top, 0, 4, max_x, "Now Playing")
            if self.current_track:
                icon = "⏸" if self.state.paused else "▶"
                np_line = f"{icon} {self.current_track.title} — {self.current_track.artist}"
                stdscr.addstr(np_top + 1, 2, truncate(np_line, max_x - 4), curses.A_BOLD)
                pos_s = format_time(self.state.position)
                dur_s = format_time(self.state.duration or (self.current_track.duration or 0))
                vol_s = f"Vol {self.state.volume}%"
                bar_w = max(8, max_x - len(pos_s) - len(dur_s) - len(vol_s) - 10)
                ratio = (self.state.position / self.state.duration) if self.state.duration > 0 else 0.0
                ratio = max(0.0, min(1.0, ratio))
                filled = int(bar_w * ratio)
                bar = "━" * filled + "─" * (bar_w - filled)
                prog_line = f"{pos_s} {bar} {dur_s}   {vol_s}"
                stdscr.addstr(np_top + 2, 2, truncate(prog_line, max_x - 4))
            else:
                stdscr.addstr(np_top + 1, 2, truncate(self.status_msg, max_x - 4), curses.A_DIM)
                keys = "/ search · H home · b save · Enter play · Space pause · n/p next/prev · q quit"
                stdscr.addstr(np_top + 2, 2, truncate(keys, max_x - 4), curses.A_DIM)

        stdscr.refresh()

    def handle_key(self, ch: int) -> bool:
        """Process a keypress; return False to quit."""
        if ch == -1:
            return True
        if self.input_mode:
            if ch in (10, 13, curses.KEY_ENTER):
                self.start_search(self.query)
            elif ch == 27:
                self.input_mode = False
            elif ch in (curses.KEY_BACKSPACE, 127, 8):
                self.query = self.query[:-1]
            elif 32 <= ch <= 126:
                self.query += chr(ch)
            return True

        if ch in (ord("q"), 3, 4):
            return False
        if ch in (ord("/"), ord("s")):
            self.input_mode = True
        elif ch in (ord("h"), ord("H")):
            self.view = "home"
            self.selected = 1
            self.scroll = 0
        elif ch == ord("b"):
            target = self.current_track
            if self.view == "tracks" and 0 <= self.selected < len(self.tracks):
                target = self.tracks[self.selected]
            elif self.view == "home":
                rows = self._home_rows()
                if 0 <= self.selected < len(rows) and rows[self.selected].track is not None:
                    target = rows[self.selected].track
            if target is not None:
                saved = self.library.toggle_saved(target)
                self.status_msg = f"{'Saved' if saved else 'Removed'}: {target.title}"
        elif ch in (curses.KEY_DOWN, ord("j")):
            if self.view == "home":
                self._move_home_selection(1)
            elif self.tracks:
                self.selected = min(len(self.tracks) - 1, self.selected + 1)
        elif ch in (curses.KEY_UP, ord("k")):
            if self.view == "home":
                self._move_home_selection(-1)
            elif self.tracks:
                self.selected = max(0, self.selected - 1)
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
            self.player.add_volume(5)
        elif ch == ord("-"):
            self.player.add_volume(-5)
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
        self.player.start()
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
