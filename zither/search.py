"""YouTube search and playlist fetching via yt-dlp."""

from __future__ import annotations

import json
import math
import re
import subprocess
from dataclasses import dataclass


@dataclass(frozen=True)
class Track:
    """Represents a playable YouTube/YouTube Music track."""

    id: str
    title: str
    artist: str
    url: str
    duration: int | None = None

    @property
    def duration_str(self) -> str:
        """Return formatted MM:SS or H:MM:SS duration string."""
        if not isinstance(self.duration, (int, float)) or not math.isfinite(self.duration) or self.duration <= 0:
            return "--:--"
        mins, secs = divmod(int(self.duration), 60)
        hours, mins = divmod(mins, 60)
        if hours:
            return f"{hours}:{mins:02d}:{secs:02d}"
        return f"{mins:02d}:{secs:02d}"


_NOISE_RE = re.compile(
    r"\s*[\(\[]\s*(?:official\s*(?:music\s*)?video|official\s*audio|lyric\s*video|lyrics|audio|hd|4k|mv)\s*[\)\]]",
    re.IGNORECASE,
)


def parse_artist_title(raw_title: str, fallback_channel: str) -> tuple[str, str]:
    """Split 'Artist - Title' cleanly and strip common YouTube video suffixes."""
    cleaned = _NOISE_RE.sub("", raw_title).strip()
    if " - " in cleaned:
        artist, title = cleaned.split(" - ", 1)
        if artist.strip() and title.strip():
            return artist.strip(), title.strip()
    channel = fallback_channel.removesuffix(" - Topic").strip() or "Unknown"
    return channel, cleaned or raw_title


def search_tracks(query: str, limit: int = 25) -> list[Track]:
    """Query YouTube via yt-dlp flat-playlist JSON and return Track objects."""
    target = query.strip()
    if not target:
        return []
    if not target.startswith(("http://", "https://")):
        target = f"ytsearch{limit}:{target}"

    cmd = [
        "yt-dlp",
        target,
        "--flat-playlist",
        "--dump-single-json",
        "--no-warnings",
    ]
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=20, check=False)
    except FileNotFoundError as exc:
        raise RuntimeError("yt-dlp not found in PATH") from exc
    except subprocess.TimeoutExpired as exc:
        raise RuntimeError("yt-dlp search timed out") from exc
    if proc.returncode != 0 or not proc.stdout.strip():
        err = proc.stderr.strip().splitlines()[-1] if proc.stderr.strip() else "yt-dlp failed"
        raise RuntimeError(err)

    try:
        data = json.loads(proc.stdout)
    except json.JSONDecodeError as exc:
        raise RuntimeError("Invalid JSON response from yt-dlp") from exc
    if not isinstance(data, dict):
        return []
    entries = data.get("entries") or ([data] if data.get("id") else [])
    tracks: list[Track] = []
    for entry in entries:
        if not isinstance(entry, dict) or not entry.get("id"):
            continue
        vid = str(entry["id"])
        url = entry.get("url") or f"https://www.youtube.com/watch?v={vid}"
        if not isinstance(url, str) or not url.startswith(("http://", "https://")):
            url = f"https://www.youtube.com/watch?v={vid}"
        raw_title = str(entry.get("title") or vid)
        channel = str(entry.get("channel") or entry.get("uploader") or "")
        artist, title = parse_artist_title(raw_title, channel)
        dur = entry.get("duration")
        valid_dur = isinstance(dur, (int, float)) and not isinstance(dur, bool) and math.isfinite(dur)
        tracks.append(
            Track(
                id=vid,
                title=title,
                artist=artist,
                url=url,
                duration=int(dur) if valid_dur else None,
            )
        )
    return tracks
