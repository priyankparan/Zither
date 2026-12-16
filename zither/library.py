"""Local persistence for Zither Home page (recently played, saved tracks, quick mixes)."""

from __future__ import annotations

import json
import os
from dataclasses import asdict
from pathlib import Path

from zither.search import Track

QUICK_MIXES: list[tuple[str, str]] = [
    ("Late Night R&B Mix", "late night r&b chill mix"),
    ("Lo-Fi Beats to Focus", "lofi hip hop beats radio"),
    ("Indie & Acoustic Chill", "indie acoustic chill playlist"),
    ("Hip-Hop & Rap Essentials", "hip hop rap hits"),
    ("Electronic & Ambient", "ambient electronic chill"),
]


def _default_data_dir() -> Path:
    xdg = os.environ.get("XDG_DATA_HOME")
    base = Path(xdg) if xdg else Path.home() / ".local" / "share"
    return base / "zither"


class LibraryStore:
    """Stores recently played and saved/bookmarked tracks in JSON."""

    def __init__(self, data_dir: Path | None = None) -> None:
        self.data_dir = data_dir or _default_data_dir()
        self.history_file = self.data_dir / "history.json"
        self.saved_file = self.data_dir / "saved.json"
        self.history: list[Track] = self._load(self.history_file)
        self.saved: list[Track] = self._load(self.saved_file)

    def _load(self, path: Path) -> list[Track]:
        if not path.exists():
            return []
        try:
            raw = json.loads(path.read_text(encoding="utf-8"))
            return [Track(**item) for item in raw if isinstance(item, dict) and "id" in item]
        except (OSError, json.JSONDecodeError, TypeError):
            return []

    def _save(self, path: Path, tracks: list[Track]) -> None:
        self.data_dir.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps([asdict(t) for t in tracks], indent=2), encoding="utf-8")

    def record_play(self, track: Track, max_items: int = 25) -> None:
        """Move track to top of recently played history."""
        self.history = [t for t in self.history if t.id != track.id]
        self.history.insert(0, track)
        self.history = self.history[:max_items]
        self._save(self.history_file, self.history)

    def toggle_saved(self, track: Track) -> bool:
        """Bookmark or unbookmark a track; returns True if now saved."""
        if any(t.id == track.id for t in self.saved):
            self.saved = [t for t in self.saved if t.id != track.id]
            self._save(self.saved_file, self.saved)
            return False
        self.saved.insert(0, track)
        self._save(self.saved_file, self.saved)
        return True

    def is_saved(self, track: Track) -> bool:
        """Return True if track is bookmarked."""
        return any(t.id == track.id for t in self.saved)
