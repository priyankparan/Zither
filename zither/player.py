"""mpv subprocess and Unix IPC socket controller."""

from __future__ import annotations

import json
import os
import socket
import subprocess
import time
from dataclasses import dataclass

from zither.search import Track


@dataclass
class PlaybackState:
    """Snapshot of current mpv playback state."""

    idle: bool = True
    paused: bool = False
    position: float = 0.0
    duration: float = 0.0
    volume: int = 70


class MpvController:
    """Controls a headless audio-only mpv instance via JSON IPC."""

    def __init__(self, socket_path: str | None = None) -> None:
        self.socket_path = socket_path or f"/tmp/zither-mpv-{os.getpid()}.sock"
        self._proc: subprocess.Popen[bytes] | None = None

    def start(self) -> None:
        """Start idle mpv daemon if not already running."""
        if self._proc is not None and self._proc.poll() is None:
            return
        if os.path.exists(self.socket_path):
            os.unlink(self.socket_path)
        cmd = [
            "mpv",
            "--no-video",
            "--load-scripts=no",
            "--idle=yes",
            "--really-quiet",
            "--volume=70",
            f"--input-ipc-server={self.socket_path}",
        ]
        self._proc = subprocess.Popen(
            cmd,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        for _ in range(40):
            if os.path.exists(self.socket_path):
                return
            time.sleep(0.05)

    def stop(self) -> None:
        """Terminate mpv and remove IPC socket."""
        if self._proc is not None and self._proc.poll() is None:
            self._command(["quit"])
            try:
                self._proc.wait(timeout=1.5)
            except subprocess.TimeoutExpired:
                self._proc.kill()
        self._proc = None
        if os.path.exists(self.socket_path):
            try:
                os.unlink(self.socket_path)
            except OSError:
                pass

    def _command(self, args: list[object]) -> object | None:
        if not os.path.exists(self.socket_path):
            return None
        payload = json.dumps({"command": args}).encode("utf-8") + b"\n"
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
                sock.settimeout(0.3)
                sock.connect(self.socket_path)
                sock.sendall(payload)
                raw = sock.recv(4096).decode("utf-8", errors="replace")
            for line in raw.splitlines():
                msg = json.loads(line)
                if "error" in msg:
                    return msg.get("data") if msg["error"] == "success" else None
        except (OSError, json.JSONDecodeError):
            return None
        return None

    def resolve_stream_url(self, page_url: str) -> str:
        """Resolve direct audio stream URL via yt-dlp so mpv needs no scripts."""
        proc = subprocess.run(
            ["yt-dlp", "-f", "bestaudio/best", "-g", "--no-warnings", page_url],
            capture_output=True,
            text=True,
            timeout=15,
            check=False,
        )
        if proc.returncode == 0 and proc.stdout.strip():
            return proc.stdout.strip().splitlines()[0]
        return page_url

    def play_track(self, track: Track) -> None:
        """Load and play a Track with clean Artist - Title metadata."""
        self.start()
        stream_url = self.resolve_stream_url(track.url)
        self._command(["set_property", "force-media-title", f"{track.artist} - {track.title}"])
        self._command(["loadfile", stream_url, "replace"])
        self._command(["set_property", "pause", False])

    def toggle_pause(self) -> None:
        self._command(["cycle", "pause"])

    def seek(self, seconds: int) -> None:
        self._command(["seek", seconds, "relative"])

    def add_volume(self, delta: int) -> None:
        self._command(["add", "volume", delta])

    def get_state(self) -> PlaybackState:
        """Poll current playback properties from mpv."""
        if self._proc is None or self._proc.poll() is not None:
            return PlaybackState(idle=True)
        idle = bool(self._command(["get_property", "idle-active"]))
        paused = bool(self._command(["get_property", "pause"]))
        pos = self._command(["get_property", "time-pos"])
        dur = self._command(["get_property", "duration"])
        vol = self._command(["get_property", "volume"])
        return PlaybackState(
            idle=idle,
            paused=paused,
            position=float(pos) if isinstance(pos, (int, float)) else 0.0,
            duration=float(dur) if isinstance(dur, (int, float)) else 0.0,
            volume=int(vol) if isinstance(vol, (int, float)) else 70,
        )
