"""Unit tests for Zither search parsing, time formatting, and TUI key handling."""

import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import MagicMock, patch

from zither.app import ZitherApp, format_time, truncate
from zither.library import LibraryStore
from zither.player import MpvController
from zither.search import Track, parse_artist_title, search_tracks


class TestSearch(unittest.TestCase):
    def test_parse_artist_title_splits_and_cleans_suffixes(self) -> None:
        artist, title = parse_artist_title(
            "John Mayer - Slow Dancing in a Burning Room (Official Audio)",
            "John Mayer - Topic",
        )
        self.assertEqual(artist, "John Mayer")
        self.assertEqual(title, "Slow Dancing in a Burning Room")

    def test_parse_artist_title_fallback_channel(self) -> None:
        artist, title = parse_artist_title("Gravity (Live)", "John Mayer - Topic")
        self.assertEqual(artist, "John Mayer")
        self.assertEqual(title, "Gravity (Live)")

    def test_track_duration_str(self) -> None:
        t = Track(id="abc", title="Song", artist="Artist", url="https://youtu.be/abc", duration=185)
        self.assertEqual(t.duration_str, "03:05")
        self.assertEqual(Track("x", "y", "z", "u", None).duration_str, "--:--")

    @patch("zither.search.subprocess.run")
    def test_search_tracks_parses_ytdlp_json(self, mock_run: MagicMock) -> None:
        mock_run.return_value = MagicMock(
            returncode=0,
            stdout=json.dumps(
                {
                    "entries": [
                        {
                            "id": "vid1",
                            "title": "Daft Punk - Instant Crush (Official Video)",
                            "channel": "Daft Punk",
                            "duration": 337,
                        }
                    ]
                }
            ),
            stderr="",
        )
        tracks = search_tracks("instant crush")
        self.assertEqual(len(tracks), 1)
        self.assertEqual(tracks[0].artist, "Daft Punk")
        self.assertEqual(tracks[0].title, "Instant Crush")
        self.assertEqual(tracks[0].url, "https://www.youtube.com/watch?v=vid1")


class TestApp(unittest.TestCase):
    def test_format_time_and_truncate(self) -> None:
        self.assertEqual(format_time(65), "01:05")
        self.assertEqual(format_time(3661), "1:01:01")
        self.assertEqual(truncate("Hello World", 5), "Hell…")

    def test_navigation_and_play(self) -> None:
        player = MagicMock()
        with tempfile.TemporaryDirectory() as tmp:
            lib = LibraryStore(data_dir=Path(tmp))
            app = ZitherApp(player=player, search_fn=lambda q: [], library=lib)
            app.view = "tracks"
            app.input_mode = False
            app.tracks = [
                Track("1", "One", "A", "https://youtu.be/1", 100),
                Track("2", "Two", "B", "https://youtu.be/2", 200),
            ]
            app.selected = 0
            app.handle_key(ord("j"))
            self.assertEqual(app.selected, 1)
            app.handle_key(10)
            player.play_track.assert_called_once_with(app.tracks[1])
            self.assertEqual(lib.history[0].id, "2")
            app.handle_key(ord("b"))
            self.assertTrue(lib.is_saved(app.tracks[1]))
            self.assertFalse(app.handle_key(ord("q")))

    def test_home_mixes_and_library_persistence(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            lib = LibraryStore(data_dir=Path(tmp))
            t = Track("x1", "Song", "Artist", "https://youtu.be/x1", 180)
            lib.record_play(t)
            lib.toggle_saved(t)
            reloaded = LibraryStore(data_dir=Path(tmp))
            self.assertEqual(reloaded.history[0].id, "x1")
            self.assertTrue(reloaded.is_saved(t))

            app = ZitherApp(player=MagicMock(), search_fn=lambda q: [], library=reloaded)
            self.assertEqual(app.view, "home")
            rows = app._home_rows()
            self.assertTrue(any(r.kind == "mix" for r in rows))
            self.assertTrue(any(r.kind == "track" for r in rows))

    @patch("zither.search.subprocess.run", side_effect=FileNotFoundError())
    def test_search_tracks_missing_ytdlp_raises_clear_error(self, _mock_run: MagicMock) -> None:
        with self.assertRaises(RuntimeError) as ctx:
            search_tracks("lofi")
        self.assertIn("yt-dlp", str(ctx.exception))

    @patch("zither.player.subprocess.run")
    def test_resolve_stream_url(self, mock_run: MagicMock) -> None:
        mock_run.return_value = MagicMock(returncode=0, stdout="https://audio.example/stream\n")
        ctrl = MpvController(socket_path="/tmp/test-zither.sock")
        self.assertEqual(ctrl.resolve_stream_url("https://youtu.be/abc"), "https://audio.example/stream")

    def test_empty_search_exits_input_mode_and_playback_errors_do_not_crash(self) -> None:
        player = MagicMock()
        player.play_track.side_effect = RuntimeError("mpv not found in PATH")
        with tempfile.TemporaryDirectory() as tmp:
            lib = LibraryStore(data_dir=Path(tmp))
            app = ZitherApp(player=player, search_fn=lambda q: [], library=lib)
            app.handle_key(ord("/"))
            self.assertTrue(app.input_mode)
            app.handle_key(10)
            self.assertFalse(app.input_mode)

            t = Track("1", "One", "A", "https://youtu.be/1", 100)
            app.tracks = [t]
            app.handle_key(ord("t"))
            self.assertEqual(app.view, "tracks")
            app.handle_key(10)
            self.assertIn("Playback error:", app.status_msg)

    def test_quick_mix_hotkey_and_wide_home_render(self) -> None:
        searched: list[str] = []
        with tempfile.TemporaryDirectory() as tmp:
            lib = LibraryStore(data_dir=Path(tmp))
            app = ZitherApp(player=MagicMock(), search_fn=lambda q: searched.append(q) or [], library=lib)
            stdscr = MagicMock()
            stdscr.getmaxyx.return_value = (30, 110)
            app.render(stdscr)
            self.assertTrue(stdscr.refresh.called)

            app.handle_key(ord("1"))
            self.assertTrue(app.query)

    def test_help_modal_toggle_scroll_and_close(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            lib = LibraryStore(data_dir=Path(tmp))
            app = ZitherApp(player=MagicMock(), search_fn=lambda q: [], library=lib)
            self.assertFalse(app.show_help)

            self.assertTrue(app.handle_key(ord("?")))
            self.assertTrue(app.show_help)

            app.handle_key(ord("j"))
            self.assertEqual(app._help_scroll, 1)
            app.handle_key(ord("k"))
            self.assertEqual(app._help_scroll, 0)

            stdscr = MagicMock()
            stdscr.getmaxyx.return_value = (30, 110)
            app.render(stdscr)
            rendered = " ".join(str(call.args[2]) for call in stdscr.addstr.call_args_list if len(call.args) >= 3)
            self.assertIn("Help — Keyboard Shortcuts", rendered)
            self.assertIn("Navigation & Views", rendered)

            # Pressing q closes the help modal instead of quitting the app
            self.assertTrue(app.handle_key(ord("q")))
            self.assertFalse(app.show_help)

    def test_volume_slider_and_mute_toggle(self) -> None:
        ctrl = MpvController(socket_path="/tmp/test-zither-vol.sock")
        self.assertEqual(ctrl.set_volume(150), 100)
        self.assertEqual(ctrl.add_volume(-120), 0)
        self.assertTrue(ctrl.toggle_mute())
        state = ctrl.get_state()
        self.assertEqual(state.volume, 0)
        self.assertTrue(state.muted)

        with tempfile.TemporaryDirectory() as tmp:
            lib = LibraryStore(data_dir=Path(tmp))
            app = ZitherApp(player=ctrl, search_fn=lambda q: [], library=lib)
            ctrl.toggle_mute()  # unmute back to False
            ctrl.set_volume(70)
            app.state = ctrl.get_state()

            app.handle_key(ord("v"))
            self.assertTrue(app.volume_mode)
            app.handle_key(ord("5"))
            self.assertEqual(app.state.volume, 50)
            app.handle_key(ord("+"))
            self.assertEqual(app.state.volume, 55)
            app.handle_key(ord("m"))
            self.assertTrue(app.state.muted)

            stdscr = MagicMock()
            stdscr.getmaxyx.return_value = (30, 110)
            app.render(stdscr)
            rendered = " ".join(str(call.args[2]) for call in stdscr.addstr.call_args_list if len(call.args) >= 3)
            self.assertIn("MUTE [", rendered)

            app.handle_key(27)
            self.assertFalse(app.volume_mode)

    def test_playlist_management_create_save_add_and_switch(self) -> None:
        player = MagicMock()
        t1 = Track("t1", "Midnight City", "M83", "https://youtu.be/t1", 240)
        t2 = Track("t2", "Resonance", "HOME", "https://youtu.be/t2", 210)
        with tempfile.TemporaryDirectory() as tmp:
            lib = LibraryStore(data_dir=Path(tmp))
            app = ZitherApp(player=player, search_fn=lambda q: [], library=lib)

            # Open Playlists view and create a playlist via prompt
            app.handle_key(ord("P"))
            self.assertEqual(app.view, "playlists")
            app.handle_key(ord("c"))
            for ch in "Night Drive":
                app.handle_key(ord(ch))
            app.handle_key(10)
            self.assertEqual(len(lib.playlists), 1)
            self.assertEqual(lib.playlists[0].name, "Night Drive")

            # Add track from Tracks view via 'a' picker
            app.tracks = [t1, t2]
            app.handle_key(ord("t"))
            self.assertEqual(app.view, "tracks")
            app.handle_key(ord("k"))
            app.handle_key(ord("a"))
            self.assertTrue(app.add_picker_open)
            app.handle_key(10)  # select first playlist "Night Drive"
            self.assertFalse(app.add_picker_open)
            self.assertEqual([t.id for t in lib.playlists[0].tracks], ["t1"])

            # Save current queue as a new playlist via 'S'
            app.handle_key(ord("S"))
            for ch in "Synthwave":
                app.handle_key(ord(ch))
            app.handle_key(10)
            self.assertEqual(len(lib.playlists), 2)
            self.assertEqual([t.id for t in lib.playlists[1].tracks], ["t1", "t2"])

            # Switch back to Night Drive in Playlists view and activate it
            app.handle_key(ord("P"))
            app.playlist_idx = 0
            app.handle_key(10)
            self.assertEqual(app.active_playlist_name, "Night Drive")
            self.assertEqual([t.id for t in app.tracks], ["t1"])
            player.play_track.assert_called_with(t1)

            # Persistence check
            reloaded = LibraryStore(data_dir=Path(tmp))
            self.assertEqual(len(reloaded.playlists), 2)
            self.assertEqual(reloaded.playlists[1].name, "Synthwave")

            # Render Playlists view without errors
            stdscr = MagicMock()
            stdscr.getmaxyx.return_value = (30, 110)
            app.render(stdscr)
            rendered = " ".join(str(c.args[2]) for c in stdscr.addstr.call_args_list if len(c.args) >= 3)
            self.assertIn("Playlists (2)", rendered)
            self.assertIn("Night Drive", rendered)

    @patch("zither.player.subprocess.run")
    def test_system_volume_sync_wpctl_two_way(self, mock_run: MagicMock) -> None:
        mock_run.return_value = MagicMock(returncode=0, stdout="Volume: 0.45 [MUTED]\n", stderr="")
        ctrl = MpvController(socket_path="/tmp/test-zither-sys.sock", system_backend="wpctl")
        state = ctrl.get_state()
        self.assertTrue(state.system_synced)
        self.assertEqual(state.volume, 45)
        self.assertTrue(state.muted)

        ctrl.set_volume(80)
        ctrl.toggle_mute()
        calls = [c.args[0] for c in mock_run.call_args_list]
        self.assertIn(["wpctl", "set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", "80%"], calls)
        self.assertIn(["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "0"], calls)

    def test_corrupted_library_preserves_valid_records(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)
            (p / "saved.json").write_text(
                json.dumps([
                    {"id": "ok1", "title": "Valid", "artist": "Artist", "url": "https://youtu.be/ok1", "duration": 120},
                    {"id": 999, "title": "BadId"},
                    "not a dict",
                    {"id": "nan1", "title": "NaNTrack", "artist": "A", "url": "https://youtu.be/nan1", "duration": float("nan")},
                ]),
                encoding="utf-8",
            )
            (p / "playlists.json").write_text(
                json.dumps([
                    "bad-entry",
                    {"name": "Mix", "tracks": [{"id": "t1", "title": "T", "artist": "A", "url": "u", "duration": 90}, {"bad": True}]},
                    {"name": "   ", "tracks": []},
                ]),
                encoding="utf-8",
            )
            lib = LibraryStore(data_dir=p)
            self.assertEqual([t.id for t in lib.saved], ["ok1", "nan1"])
            self.assertIsNone(lib.saved[1].duration)
            self.assertEqual(len(lib.playlists), 1)
            self.assertEqual(lib.playlists[0].name, "Mix")
            self.assertEqual([t.id for t in lib.playlists[0].tracks], ["t1"])

    @patch("zither.search.subprocess.run")
    def test_search_tracks_handles_malformed_entries_and_nan(self, mock_run: MagicMock) -> None:
        mock_run.return_value = MagicMock(
            returncode=0,
            stdout=json.dumps(["not-a-dict"]),
            stderr="",
        )
        self.assertEqual(search_tracks("test"), [])

        mock_run.return_value = MagicMock(
            returncode=0,
            stdout=json.dumps({
                "entries": [
                    None,
                    {"id": "ok", "title": "Track", "channel": "Ch", "duration": float("nan")},
                    {"id": "", "url": 123, "title": "MissingUrl"},
                ]
            }),
            stderr="",
        )
        res = search_tracks("test")
        self.assertEqual(len(res), 1)
        self.assertIsNone(res[0].duration)

    def test_sanitize_control_chars_home_header_snap_and_track_clamp(self) -> None:
        self.assertEqual(format_time(float("nan")), "00:00")
        self.assertEqual(format_time(float("inf")), "00:00")

        with tempfile.TemporaryDirectory() as tmp:
            lib = LibraryStore(data_dir=Path(tmp))
            bad_track = Track("b1", "Bad\nTitle\x1b[31mRed\x07", "Art\r\tName", "https://youtu.be/b1", 100)
            lib.toggle_saved(bad_track)
            app = ZitherApp(player=MagicMock(), search_fn=lambda q: [], library=lib)

            # Move selection onto the saved track row on Home, then unsave via 'b'
            rows = app._home_rows()
            saved_idx = next(i for i, r in enumerate(rows) if r.kind == "track" and r.track and r.track.id == "b1")
            app.selected = saved_idx
            app.handle_key(ord("b"))
            new_rows = app._home_rows()
            self.assertNotEqual(new_rows[app.selected].kind, "header")

            # Tracks selection clamps cleanly when queue shrinks
            app.view = "tracks"
            app.tracks = [bad_track]
            app.selected = 99
            stdscr = MagicMock()
            stdscr.getmaxyx.return_value = (24, 80)
            app.render(stdscr)
            self.assertEqual(app.selected, 0)
            rendered = " ".join(str(c.args[2]) for c in stdscr.addstr.call_args_list if len(c.args) >= 3)
            self.assertNotIn("\x1b", rendered)
            self.assertNotIn("\n", rendered)

            app.selected = 50
            app.handle_key(ord("k"))
            self.assertEqual(app.selected, 0)


if __name__ == "__main__":
    unittest.main()
