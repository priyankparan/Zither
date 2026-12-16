"""mpv subprocess, Unix IPC socket controller, and system volume synchronization."""

from __future__ import annotations

import json
import os
import re
import shutil
import socket
import subprocess
import time
from dataclasses import dataclass

from zither.search import Track

_WPCTL_RE = re.compile(r"Volume:\s*([0-9]+(?:\.[0-9]+)?)")
_PCT_RE = re.compile(r"(\d+)%")
_AMIXER_MUTE_RE = re.compile(r"\[(on|off)\]", re.IGNORECASE)


def detect_system_volume_backend() -> str | None:
    """Return the first available system audio mixer CLI ('wpctl', 'pactl', 'amixer') or None."""
    for tool in ("wpctl", "pactl", "amixer"):
        if shutil.which(tool):
            return tool
    return None


def read_system_volume(backend: str | None) -> tuple[int, bool] | None:
    """Read (volume_pct, muted) from the system audio mixer, or None if unavailable."""
    if backend is None:
        return None
    try:
        if backend == "wpctl":
            proc = subprocess.run(
                ["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"],
                capture_output=True,
                text=True,
                timeout=1.0,
                check=False,
            )
            if proc.returncode != 0:
                return None
            m = _WPCTL_RE.search(proc.stdout)
            if not m:
                return None
            vol = max(0, min(100, int(round(float(m.group(1)) * 100))))
            muted = "[MUTED]" in proc.stdout.upper()
            return vol, muted

        if backend == "pactl":
            v_proc = subprocess.run(
                ["pactl", "get-sink-volume", "@DEFAULT_SINK@"],
                capture_output=True,
                text=True,
                timeout=1.0,
                check=False,
            )
            m_proc = subprocess.run(
                ["pactl", "get-sink-mute", "@DEFAULT_SINK@"],
                capture_output=True,
                text=True,
                timeout=1.0,
                check=False,
            )
            if v_proc.returncode != 0:
                return None
            vm = _PCT_RE.search(v_proc.stdout)
            if not vm:
                return None
            vol = max(0, min(100, int(vm.group(1))))
            muted = "yes" in m_proc.stdout.lower() if m_proc.returncode == 0 else False
            return vol, muted

        if backend == "amixer":
            proc = subprocess.run(
                ["amixer", "sget", "Master"],
                capture_output=True,
                text=True,
                timeout=1.0,
                check=False,
            )
            if proc.returncode != 0:
                return None
            vm = _PCT_RE.search(proc.stdout)
            if not vm:
                return None
            vol = max(0, min(100, int(vm.group(1))))
            mm = _AMIXER_MUTE_RE.search(proc.stdout)
            muted = (mm.group(1).lower() == "off") if mm else False
            return vol, muted
    except (OSError, subprocess.TimeoutExpired, ValueError):
        return None
    return None


def write_system_volume(backend: str | None, volume: int | None = None, muted: bool | None = None) -> bool:
    """Push volume (0..100) and/or mute state to the system audio mixer."""
    if backend is None:
        return False
    ok = False
    try:
        if backend == "wpctl":
            if volume is not None:
                clamped = max(0, min(100, int(volume)))
                r = subprocess.run(
                    ["wpctl", "set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", f"{clamped}%"],
                    capture_output=True,
                    timeout=1.0,
                    check=False,
                )
                ok = ok or r.returncode == 0
            if muted is not None:
                r = subprocess.run(
                    ["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "1" if muted else "0"],
                    capture_output=True,
                    timeout=1.0,
                    check=False,
                )
                ok = ok or r.returncode == 0
            return ok

        if backend == "pactl":
            if volume is not None:
                clamped = max(0, min(100, int(volume)))
                r = subprocess.run(
                    ["pactl", "set-sink-volume", "@DEFAULT_SINK@", f"{clamped}%"],
                    capture_output=True,
                    timeout=1.0,
                    check=False,
                )
                ok = ok or r.returncode == 0
            if muted is not None:
                r = subprocess.run(
                    ["pactl", "set-sink-mute", "@DEFAULT_SINK@", "1" if muted else "0"],
                    capture_output=True,
                    timeout=1.0,
                    check=False,
                )
                ok = ok or r.returncode == 0
            return ok

        if backend == "amixer":
            if volume is not None:
                clamped = max(0, min(100, int(volume)))
                r = subprocess.run(
                    ["amixer", "sset", "Master", f"{clamped}%"],
                    capture_output=True,
                    timeout=1.0,
                    check=False,
                )
                ok = ok or r.returncode == 0
            if muted is not None:
                r = subprocess.run(
                    ["amixer", "sset", "Master", "mute" if muted else "unmute"],
                    capture_output=True,
                    timeout=1.0,
                    check=False,
                )
                ok = ok or r.returncode == 0
            return ok
    except (OSError, subprocess.TimeoutExpired):
        return False
    return False


@dataclass
class PlaybackState:
    """Snapshot of current mpv playback state."""

    idle: bool = True
    paused: bool = False
    position: float = 0.0
    duration: float = 0.0
    volume: int = 70
    muted: bool = False
    system_synced: bool = False


class MpvController:
    """Controls a headless audio-only mpv instance via JSON IPC and syncs with system volume."""

    def __init__(self, socket_path: str | None = None, system_backend: str | None = None) -> None:
        self.socket_path = socket_path or f"/tmp/zither-mpv-{os.getpid()}.sock"
        self._proc: subprocess.Popen[bytes] | None = None
        self.system_backend = system_backend if system_backend is not None else detect_system_volume_backend()
        self._volume = 70
        self._muted = False
        self._last_sys_poll = 0.0
        self.sync_from_system(force=True)

    def sync_from_system(self, force: bool = False) -> bool:
        """Pull current volume/mute from the OS mixer and mirror into mpv if changed."""
        if self.system_backend is None:
            return False
        now = time.monotonic()
        if not force and (now - self._last_sys_poll) < 1.0:
            return False
        self._last_sys_poll = now
        sys_state = read_system_volume(self.system_backend)
        if sys_state is None:
            return False
        sys_vol, sys_muted = sys_state
        changed = (sys_vol != self._volume) or (sys_muted != self._muted)
        self._volume = sys_vol
        self._muted = sys_muted
        if changed and self._proc is not None and self._proc.poll() is None:
            self._command(["set_property", "volume", self._volume])
            self._command(["set_property", "mute", self._muted])
        return True

    def start(self) -> None:
        """Start idle mpv daemon if not already running."""
        if self._proc is not None and self._proc.poll() is None:
            return
        self.sync_from_system(force=True)
        if os.path.exists(self.socket_path):
            os.unlink(self.socket_path)
        cmd = [
            "mpv",
            "--no-video",
            "--load-scripts=no",
            "--idle=yes",
            "--really-quiet",
            f"--volume={self._volume}",
            f"--mute={'yes' if self._muted else 'no'}",
            f"--input-ipc-server={self.socket_path}",
        ]
        try:
            self._proc = subprocess.Popen(
                cmd,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
        except FileNotFoundError as exc:
            self._proc = None
            raise RuntimeError("mpv not found in PATH") from exc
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
        try:
            proc = subprocess.run(
                ["yt-dlp", "-f", "bestaudio/best", "-g", "--no-warnings", page_url],
                capture_output=True,
                text=True,
                timeout=15,
                check=False,
            )
            if proc.returncode == 0 and proc.stdout.strip():
                return proc.stdout.strip().splitlines()[0]
        except (FileNotFoundError, subprocess.TimeoutExpired):
            pass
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

    def set_volume(self, value: int) -> int:
        self._volume = max(0, min(100, int(value)))
        self._command(["set_property", "volume", self._volume])
        write_system_volume(self.system_backend, volume=self._volume)
        self._last_sys_poll = time.monotonic()
        return self._volume

    def add_volume(self, delta: int) -> int:
        return self.set_volume(self._volume + delta)

    def toggle_mute(self) -> bool:
        self._muted = not self._muted
        self._command(["set_property", "mute", self._muted])
        write_system_volume(self.system_backend, muted=self._muted)
        self._last_sys_poll = time.monotonic()
        return self._muted

    def get_state(self) -> PlaybackState:
        """Poll current playback properties from mpv and sync with system volume."""
        self.sync_from_system()
        sys_synced = self.system_backend is not None
        if self._proc is None or self._proc.poll() is not None:
            return PlaybackState(
                idle=True,
                volume=self._volume,
                muted=self._muted,
                system_synced=sys_synced,
            )
        idle = bool(self._command(["get_property", "idle-active"]))
        paused = bool(self._command(["get_property", "pause"]))
        pos = self._command(["get_property", "time-pos"])
        dur = self._command(["get_property", "duration"])
        vol = self._command(["get_property", "volume"])
        muted = self._command(["get_property", "mute"])
        if not sys_synced:
            if isinstance(vol, (int, float)):
                self._volume = max(0, min(100, int(round(vol))))
            if isinstance(muted, bool):
                self._muted = muted
        return PlaybackState(
            idle=idle,
            paused=paused,
            position=float(pos) if isinstance(pos, (int, float)) else 0.0,
            duration=float(dur) if isinstance(dur, (int, float)) else 0.0,
            volume=self._volume,
            muted=self._muted,
            system_synced=sys_synced,
        )
