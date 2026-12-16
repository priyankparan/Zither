"""MPRIS2 D-Bus service for Zither (optional desktop media integration)."""

from __future__ import annotations

import threading
from typing import Any, Callable

try:
    import dbus
    import dbus.mainloop.glib
    import dbus.service
    from gi.repository import GLib

    _HAS_MPRIS_DEPS = True
except ImportError:
    dbus = None  # type: ignore[assignment]
    GLib = None  # type: ignore[assignment]
    _HAS_MPRIS_DEPS = False

from zither.search import Track

_MPRIS_IFACE = "org.mpris.MediaPlayer2"
_PLAYER_IFACE = "org.mpris.MediaPlayer2.Player"
_PROPS_IFACE = "org.freedesktop.DBus.Properties"
_BUS_NAME = "org.mpris.MediaPlayer2.zither"
_OBJ_PATH = "/org/mpris/MediaPlayer2"

if _HAS_MPRIS_DEPS:

    class _MprisObject(dbus.service.Object):
        """D-Bus object implementing org.mpris.MediaPlayer2 and .Player."""

        def __init__(
            self,
            bus: Any,
            on_play_pause: Callable[[], None],
            on_next: Callable[[], None],
            on_prev: Callable[[], None],
            on_stop: Callable[[], None],
        ) -> None:
            super().__init__(bus, _OBJ_PATH)
            self._on_play_pause = on_play_pause
            self._on_next = on_next
            self._on_prev = on_prev
            self._on_stop = on_stop
            self.status = "Stopped"
            self.position_us = 0
            self.metadata: dict[str, object] = {}

        @dbus.service.method(_MPRIS_IFACE)
        def Raise(self) -> None:
            pass

        @dbus.service.method(_MPRIS_IFACE)
        def Quit(self) -> None:
            pass

        @dbus.service.method(_PLAYER_IFACE)
        def PlayPause(self) -> None:
            self._on_play_pause()

        @dbus.service.method(_PLAYER_IFACE)
        def Play(self) -> None:
            if self.status == "Paused":
                self._on_play_pause()

        @dbus.service.method(_PLAYER_IFACE)
        def Pause(self) -> None:
            if self.status == "Playing":
                self._on_play_pause()

        @dbus.service.method(_PLAYER_IFACE)
        def Next(self) -> None:
            self._on_next()

        @dbus.service.method(_PLAYER_IFACE)
        def Previous(self) -> None:
            self._on_prev()

        @dbus.service.method(_PLAYER_IFACE)
        def Stop(self) -> None:
            self._on_stop()

        def _root_props(self) -> dict[str, object]:
            return {
                "CanQuit": False,
                "CanRaise": False,
                "HasTrackList": False,
                "Identity": "Zither",
                "DesktopEntry": "zither",
                "SupportedUriSchemes": dbus.Array(["https", "http"], signature="s"),
                "SupportedMimeTypes": dbus.Array(["audio/mpeg", "audio/mp4", "audio/webm"], signature="s"),
            }

        def _player_props(self) -> dict[str, object]:
            return {
                "PlaybackStatus": self.status,
                "LoopStatus": "None",
                "Rate": 1.0,
                "Shuffle": False,
                "Metadata": dbus.Dictionary(self.metadata, signature="sv"),
                "Volume": 1.0,
                "Position": dbus.Int64(self.position_us),
                "MinimumRate": 1.0,
                "MaximumRate": 1.0,
                "CanGoNext": True,
                "CanGoPrevious": True,
                "CanPlay": True,
                "CanPause": True,
                "CanSeek": False,
                "CanControl": True,
            }

        @dbus.service.method(_PROPS_IFACE, in_signature="ss", out_signature="v")
        def Get(self, interface_name: str, property_name: str) -> object:
            if interface_name == _MPRIS_IFACE:
                return self._root_props()[property_name]
            if interface_name == _PLAYER_IFACE:
                return self._player_props()[property_name]
            raise dbus.exceptions.DBusException(f"Unknown interface: {interface_name}")

        @dbus.service.method(_PROPS_IFACE, in_signature="s", out_signature="a{sv}")
        def GetAll(self, interface_name: str) -> dict[str, object]:
            if interface_name == _MPRIS_IFACE:
                return self._root_props()
            if interface_name == _PLAYER_IFACE:
                return self._player_props()
            return {}

        @dbus.service.method(_PROPS_IFACE, in_signature="ssv")
        def Set(self, interface_name: str, property_name: str, value: object) -> None:
            pass

        @dbus.service.signal(_PROPS_IFACE, signature="sa{sv}as")
        def PropertiesChanged(
            self,
            interface_name: str,
            changed_properties: dict[str, object],
            invalidated_properties: list[str],
        ) -> None:
            pass


class MprisService:
    """Thread-safe wrapper around Zither's MPRIS2 D-Bus object."""

    def __init__(
        self,
        on_play_pause: Callable[[], None],
        on_next: Callable[[], None],
        on_prev: Callable[[], None],
        on_stop: Callable[[], None],
    ) -> None:
        self._callbacks = (on_play_pause, on_next, on_prev, on_stop)
        self._loop: Any = None
        self._obj: Any = None
        self._thread: threading.Thread | None = None

    def start(self) -> None:
        """Start GLib D-Bus loop in a daemon thread (no-op if D-Bus unavailable)."""
        if not _HAS_MPRIS_DEPS or self._thread is not None:
            return
        try:
            dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
            bus = dbus.SessionBus()
            dbus.service.BusName(_BUS_NAME, bus)
            self._obj = _MprisObject(bus, *self._callbacks)
            self._loop = GLib.MainLoop()
            self._thread = threading.Thread(target=self._loop.run, daemon=True)
            self._thread.start()
        except Exception:
            self._obj = None
            self._loop = None

    def update(self, track: Track | None, paused: bool, idle: bool, position_s: float, duration_s: float) -> None:
        """Push updated track/playback metadata to D-Bus."""
        if not _HAS_MPRIS_DEPS or self._obj is None:
            return
        status = "Stopped" if (idle or track is None) else ("Paused" if paused else "Playing")
        length_us = int((duration_s or (track.duration if track and track.duration else 0)) * 1_000_000)
        if track is None:
            meta: dict[str, object] = {}
        else:
            safe_id = "".join(c if c.isalnum() else "_" for c in track.id) or "track"
            meta = {
                "mpris:trackid": dbus.ObjectPath(f"/org/mpris/MediaPlayer2/Track/{safe_id}"),
                "xesam:title": track.title,
                "xesam:artist": dbus.Array([track.artist], signature="s"),
                "xesam:url": track.url,
                "mpris:length": dbus.Int64(max(0, length_us)),
            }

        def _apply() -> bool:
            if self._obj is None:
                return False
            self._obj.position_us = max(0, int(position_s * 1_000_000))
            changed: dict[str, object] = {}
            if self._obj.status != status:
                self._obj.status = status
                changed["PlaybackStatus"] = status
            if self._obj.metadata != meta:
                self._obj.metadata = meta
                changed["Metadata"] = dbus.Dictionary(meta, signature="sv")
            if changed:
                self._obj.PropertiesChanged(_PLAYER_IFACE, changed, [])
            return False

        GLib.idle_add(_apply)

    def stop(self) -> None:
        """Stop the D-Bus main loop."""
        if _HAS_MPRIS_DEPS and self._loop is not None:
            GLib.idle_add(self._loop.quit)
            self._loop = None
        self._obj = None
        self._thread = None
