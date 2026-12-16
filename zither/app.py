"""Curses TUI for Zither."""

from __future__ import annotations

import curses
import random
import threading
import time
from typing import Callable

from zither.mpris import MprisService
from zither.player import MpvController, PlaybackState
from zither.search import Track, search_tracks

_SPINNER = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"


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
    ) -> None:
        self.player = player or MpvController()
        self.search_fn = search_fn
        self.tracks: list[Track] = []
        self.selected = 0
        self.scroll = 0
        self.current_index: int | None = None
        self.current_track: Track | None = None
        self.shuffle = False
        self.repeat = False

        self.query = ""
        self.input_mode = True
        self.searching = False
        self.status_msg = "Press / to search YouTube Music"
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

    def play_index(self, idx: int) -> None:
        """Start playing track at index."""
        if not (0 <= idx < len(self.tracks)):
            return
        track = self.tracks[idx]
        self.current_index = idx
        self.current_track = track
        self._was_playing = False
        self.status_msg = f"Loading: {track.title}"
        self.player.play_track(track)

    def play_next(self) -> None:
        """Advance to next track (supports shuffle and repeat)."""
        if not self.tracks:
            return
        if self.repeat and self.current_index is not None:
            self.play_index(self.current_index)
            return
        if self.shuffle:
            nxt = random.randrange(len(self.tracks))
            self.play_index(nxt)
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

    def render(self, stdscr: curses.window) -> None:
        """Render the full TUI frame."""
        stdscr.erase()
        max_y, max_x = stdscr.getmaxyx()
        if max_y < 10 or max_x < 40:
            stdscr.addstr(0, 0, "Terminal too small")
            stdscr.refresh()
            return

        with self._lock:
            # 1. Header line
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

            # 2. Search box (y=1..3)
            self._draw_box(stdscr, 1, 0, 3, max_x, "Search" + (" (typing)" if self.input_mode else ""))
            prompt = f"   {self.query}"
            if self.input_mode:
                prompt += "▏"
            elif not self.query:
                prompt = "   Press / or s to search YouTube Music..."
            attr = curses.A_NORMAL if self.input_mode else curses.A_DIM
            stdscr.addstr(2, 1, truncate(prompt, max_x - 3), attr)

            # 3. Track list box (y=4 .. max_y-5)
            list_top = 4
            list_h = max_y - 8
            self._draw_box(stdscr, list_top, 0, list_h, max_x, "Tracks")
            inner_h = max(1, list_h - 2)
            inner_w = max(10, max_x - 4)

            if self.selected < self.scroll:
                self.scroll = self.selected
            elif self.selected >= self.scroll + inner_h:
                self.scroll = self.selected - inner_h + 1

            if not self.tracks:
                hint = "Searching..." if self.searching else self.status_msg
                stdscr.addstr(list_top + 1, 2, truncate(hint, inner_w), curses.A_DIM)
            else:
                dur_w = 7
                art_w = min(24, max(12, inner_w // 4))
                title_w = max(10, inner_w - dur_w - art_w - 6)
                for i in range(inner_h):
                    idx = self.scroll + i
                    if idx >= len(self.tracks):
                        break
                    t = self.tracks[idx]
                    is_sel = idx == self.selected
                    is_cur = idx == self.current_index
                    prefix = "▶ " if is_cur else ("▸ " if is_sel else "  ")
                    line = (
                        f"{prefix}{truncate(t.title, title_w):<{title_w}}  "
                        f"{truncate(t.artist, art_w):<{art_w}}  "
                        f"{t.duration_str:>{dur_w - 2}}"
                    )
                    row_attr = curses.A_REVERSE if is_sel else (curses.A_BOLD if is_cur else curses.A_NORMAL)
                    stdscr.addstr(list_top + 1 + i, 2, truncate(line, inner_w), row_attr)

            # 4. Now Playing box (bottom 4 rows)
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
                keys = "/ search · Enter play · Space pause · n/p next/prev · ←/→ seek · +/- vol · q quit"
                stdscr.addstr(np_top + 2, 2, truncate(keys, max_x - 4), curses.A_DIM)

        stdscr.refresh()

    def handle_key(self, ch: int) -> bool:
        """Process a keypress; return False to quit."""
        if ch == -1:
            return True
        if self.input_mode:
            if ch in (10, 13, curses.KEY_ENTER):
                self.start_search(self.query)
            elif ch == 27:  # Esc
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
        elif ch in (curses.KEY_DOWN, ord("j")) and self.tracks:
            self.selected = min(len(self.tracks) - 1, self.selected + 1)
        elif ch in (curses.KEY_UP, ord("k")) and self.tracks:
            self.selected = max(0, self.selected - 1)
        elif ch in (10, 13, curses.KEY_ENTER) and self.tracks:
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
