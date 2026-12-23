"""Input devices for the session's own compositor. They come from the emulated input server KWin
hands out over the session's own bus, so what they send can reach no other compositor. `libei`,
which speaks to it, has no Python binding, so its functions are called as they are."""

from __future__ import annotations

import ctypes
import select
import time
from ctypes import c_bool, c_char_p, c_double, c_int, c_uint32, c_uint64, c_void_p

import dbus

# `libei.h`'s names.
CAPABILITY_KEYBOARD = 1 << 2
CAPABILITY_TOUCH = 1 << 3
EVENT_DISCONNECT, EVENT_SEAT_ADDED, EVENT_DEVICE_RESUMED = 2, 3, 8

FUNCTIONS = {
    "ei_new_sender": (c_void_p, [c_void_p]),
    "ei_configure_name": (None, [c_void_p, c_char_p]),
    "ei_setup_backend_fd": (c_int, [c_void_p, c_int]),
    "ei_get_fd": (c_int, [c_void_p]),
    "ei_dispatch": (None, [c_void_p]),
    "ei_get_event": (c_void_p, [c_void_p]),
    "ei_event_get_type": (c_int, [c_void_p]),
    "ei_event_get_seat": (c_void_p, [c_void_p]),
    "ei_event_get_device": (c_void_p, [c_void_p]),
    "ei_event_unref": (c_void_p, [c_void_p]),
    "ei_device_ref": (c_void_p, [c_void_p]),
    "ei_device_has_capability": (c_bool, [c_void_p, c_int]),
    "ei_device_start_emulating": (None, [c_void_p, c_uint32]),
    "ei_device_keyboard_key": (None, [c_void_p, c_uint32, c_bool]),
    "ei_device_touch_new": (c_void_p, [c_void_p]),
    "ei_touch_down": (None, [c_void_p, c_double, c_double]),
    "ei_touch_motion": (None, [c_void_p, c_double, c_double]),
    "ei_touch_up": (None, [c_void_p]),
    "ei_touch_unref": (c_void_p, [c_void_p]),
    "ei_device_frame": (None, [c_void_p, c_uint64]),
    "ei_now": (c_uint64, [c_void_p]),
}


class Emulated:
    def __init__(self, bus: dbus.Bus, client: str, kwin_types: int, capability: int, what: str):
        """A device of `capability`, `what` it is, for the client KWin knows as `client`, from
        KWin's `connectToEIS` asked for `kwin_types` (its own flags: 1 a keyboard, 2 a pointer, 4
        a touchscreen). KWin takes the device away with the cookie."""
        self.ei = ctypes.CDLL("libei.so.1")
        for name, (result, arguments) in FUNCTIONS.items():
            function = getattr(self.ei, name)
            function.restype, function.argtypes = result, arguments
        self.capability, self.what = capability, what
        server = dbus.Interface(
            bus.get_object("org.freedesktop.a11y.Manager", "/org/kde/KWin/EIS/RemoteDesktop"),
            "org.kde.KWin.EIS.RemoteDesktop",
        )
        descriptor, self.cookie = server.connectToEIS(dbus.Int32(kwin_types))
        self.context = self.ei.ei_new_sender(None)
        self.ei.ei_configure_name(self.context, client.encode())
        if self.ei.ei_setup_backend_fd(self.context, descriptor.take()) != 0:
            raise RuntimeError("KWin's emulated input server refused the connection")
        self.device = None
        end = time.monotonic() + 10
        while self.device is None:
            if time.monotonic() > end:
                raise RuntimeError(f"KWin gave no {what}")
            select.select([self.ei.ei_get_fd(self.context)], [], [], 0.5)
            self.read()
        time.sleep(0.2)

    def read(self) -> None:
        self.ei.ei_dispatch(self.context)
        while event := self.ei.ei_get_event(self.context):
            kind = self.ei.ei_event_get_type(event)
            if kind == EVENT_SEAT_ADDED:
                seat = c_void_p(self.ei.ei_event_get_seat(event))
                self.ei.ei_seat_bind_capabilities(seat, c_int(self.capability), None)
            elif kind == EVENT_DEVICE_RESUMED:
                device = self.ei.ei_event_get_device(event)
                if self.ei.ei_device_has_capability(device, self.capability):
                    self.device = self.ei.ei_device_ref(device)
                    self.ei.ei_device_start_emulating(self.device, 1)
            elif kind == EVENT_DISCONNECT:
                raise RuntimeError(f"KWin closed the {self.what}")
            self.ei.ei_event_unref(event)

    def frame(self) -> None:
        """Sends what was given since the last frame, as one."""
        self.ei.ei_device_frame(self.device, self.ei.ei_now(self.context))
