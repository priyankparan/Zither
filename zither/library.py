"""Local persistence for Zither Home page (recently played, saved tracks, quick mixes)."""

from __future__ import annotations

import json
import math
import os
from dataclasses import asdict, dataclass, field
from pathlib import Path

from zither.search import Track


@dataclass
class Playlist:
    """A user-created custom playlist."""

    name: str
    tracks: list[Track] = field(default_factory=list)


QUICK_MIXES: list[tuple[str, str]] = [
    ("Late Night R&B Mix", "late night r&b chill mix"),
    ("Lo-Fi Beats to Focus", "lofi hip hop beats radio"),
    ("Indie & Acoustic Chill", "indie acoustic chill playlist"),
    ("Hip-Hop & Rap Essentials", "hip hop rap hits"),
    ("Electronic & Ambient", "ambient electronic chill"),
]

MIX_SUBTITLES: dict[str, str] = {
    "Late Night R&B Mix": "Smooth nocturnal grooves & slow jams",
    "Lo-Fi Beats to Focus": "Warm chillhop & instrumental study beats",
    "Indie & Acoustic Chill": "Mellow guitars & laid-back vocals",
    "Hip-Hop & Rap Essentials": "Classic bars & modern heavy hitters",
    "Electronic & Ambient": "Deep synthscapes & downtempo textures",
}


def _default_data_dir() -> Path:
    xdg = os.environ.get("XDG_DATA_HOME")
    base = Path(xdg) if xdg else Path.home() / ".local" / "share"
    return base / "zither"


class LibraryStore:
    """Stores recently played, saved/bookmarked tracks, and custom playlists in JSON."""

    def __init__(self, data_dir: Path | None = None) -> None:
        self.data_dir = data_dir or _default_data_dir()
        self.history_file = self.data_dir / "history.json"
        self.saved_file = self.data_dir / "saved.json"
        self.playlists_file = self.data_dir / "playlists.json"
        self.history: list[Track] = self._load(self.history_file)
        self.saved: list[Track] = self._load(self.saved_file)
        self.playlists: list[Playlist] = self._load_playlists(self.playlists_file)

    def _parse_track(self, item: object) -> Track | None:
        if not isinstance(item, dict):
            return None
        vid = item.get("id")
        title = item.get("title")
        artist = item.get("artist")
        url = item.get("url")
        if not isinstance(vid, str) or not vid:
            return None
        dur = item.get("duration")
        valid_dur = isinstance(dur, (int, float)) and not isinstance(dur, bool) and math.isfinite(dur)
        duration = int(dur) if valid_dur else None
        return Track(
            id=vid,
            title=str(title) if isinstance(title, str) else vid,
            artist=str(artist) if isinstance(artist, str) else "Unknown",
            url=str(url) if isinstance(url, str) else f"https://www.youtube.com/watch?v={vid}",
            duration=duration,
        )

    def _load(self, path: Path) -> list[Track]:
        if not path.exists():
            return []
        try:
            raw = json.loads(path.read_text(encoding="utf-8"))
            if not isinstance(raw, list):
                return []
            tracks: list[Track] = []
            for item in raw:
                t = self._parse_track(item)
                if t is not None:
                    tracks.append(t)
            return tracks
        except (OSError, json.JSONDecodeError, TypeError, ValueError):
            return []

    def _save(self, path: Path, tracks: list[Track]) -> None:
        self.data_dir.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps([asdict(t) for t in tracks], indent=2), encoding="utf-8")

    def _load_playlists(self, path: Path) -> list[Playlist]:
        if not path.exists():
            return []
        try:
            raw = json.loads(path.read_text(encoding="utf-8"))
            if not isinstance(raw, list):
                return []
            result: list[Playlist] = []
            for item in raw:
                if not isinstance(item, dict) or not isinstance(item.get("name"), str):
                    continue
                name = item["name"].strip()
                if not name:
                    continue
                tracks_raw = item.get("tracks")
                if not isinstance(tracks_raw, list):
                    tracks_raw = []
                tracks: list[Track] = []
                for t_raw in tracks_raw:
                    t = self._parse_track(t_raw)
                    if t is not None:
                        tracks.append(t)
                result.append(Playlist(name=name, tracks=tracks))
            return result
        except (OSError, json.JSONDecodeError, TypeError, ValueError):
            return []

    def _save_playlists(self) -> None:
        self.data_dir.mkdir(parents=True, exist_ok=True)
        payload = [
            {"name": pl.name, "tracks": [asdict(t) for t in pl.tracks]}
            for pl in self.playlists
        ]
        self.playlists_file.write_text(json.dumps(payload, indent=2), encoding="utf-8")

    def get_playlist(self, name: str) -> Playlist | None:
        """Find a playlist by name (case-insensitive)."""
        key = name.strip().lower()
        for pl in self.playlists:
            if pl.name.lower() == key:
                return pl
        return None

    def create_playlist(self, name: str, tracks: list[Track] | None = None) -> Playlist:
        """Create a new custom playlist or return existing one if name matches."""
        clean = name.strip()
        if not clean:
            raise ValueError("Playlist name cannot be empty")
        existing = self.get_playlist(clean)
        if existing is not None:
            if tracks:
                seen = {t.id for t in existing.tracks}
                for t in tracks:
                    if t.id not in seen:
                        existing.tracks.append(t)
                        seen.add(t.id)
                self._save_playlists()
            return existing
        pl = Playlist(name=clean, tracks=list(tracks or []))
        self.playlists.append(pl)
        self._save_playlists()
        return pl

    def save_playlist(self, name: str, tracks: list[Track]) -> Playlist:
        """Create or overwrite a named playlist with the given tracks."""
        clean = name.strip()
        if not clean:
            raise ValueError("Playlist name cannot be empty")
        existing = self.get_playlist(clean)
        if existing is not None:
            existing.tracks = list(tracks)
            self._save_playlists()
            return existing
        pl = Playlist(name=clean, tracks=list(tracks))
        self.playlists.append(pl)
        self._save_playlists()
        return pl

    def delete_playlist(self, name: str) -> bool:
        """Delete a playlist by name; returns True if removed."""
        key = name.strip().lower()
        before = len(self.playlists)
        self.playlists = [pl for pl in self.playlists if pl.name.lower() != key]
        if len(self.playlists) != before:
            self._save_playlists()
            return True
        return False

    def add_to_playlist(self, playlist_name: str, track: Track) -> bool:
        """Add track to a playlist if not already present; returns True if added."""
        pl = self.get_playlist(playlist_name)
        if pl is None:
            pl = self.create_playlist(playlist_name)
        if any(t.id == track.id for t in pl.tracks):
            return False
        pl.tracks.append(track)
        self._save_playlists()
        return True

    def remove_from_playlist(self, playlist_name: str, track_id: str) -> bool:
        """Remove a track from a playlist by track ID; returns True if removed."""
        pl = self.get_playlist(playlist_name)
        if pl is None:
            return False
        before = len(pl.tracks)
        pl.tracks = [t for t in pl.tracks if t.id != track_id]
        if len(pl.tracks) != before:
            self._save_playlists()
            return True
        return False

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
