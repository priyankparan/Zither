"""Unit tests for Zither search parsing, time formatting, and TUI key handling."""

import json
import unittest
from unittest.mock import MagicMock, patch

from zither.app import ZitherApp, format_time, truncate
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
        app = ZitherApp(player=player, search_fn=lambda q: [])
        app.input_mode = False
        app.tracks = [
            Track("1", "One", "A", "https://youtu.be/1", 100),
            Track("2", "Two", "B", "https://youtu.be/2", 200),
        ]
        app.handle_key(ord("j"))
        self.assertEqual(app.selected, 1)
        app.handle_key(10)
        player.play_track.assert_called_once_with(app.tracks[1])
        self.assertFalse(app.handle_key(ord("q")))

    @patch("zither.player.subprocess.run")
    def test_resolve_stream_url(self, mock_run: MagicMock) -> None:
        mock_run.return_value = MagicMock(returncode=0, stdout="https://audio.example/stream\n")
        ctrl = MpvController(socket_path="/tmp/test-zither.sock")
        self.assertEqual(ctrl.resolve_stream_url("https://youtu.be/abc"), "https://audio.example/stream")


if __name__ == "__main__":
    unittest.main()
