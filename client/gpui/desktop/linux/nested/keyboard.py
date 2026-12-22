"""Keys for the session's own compositor. They go to the emulated input server KWin hands out over
the session's own bus, so what is typed can reach no other compositor. `libei`, which speaks to it,
has no Python binding, so its functions are called as they are."""

from __future__ import annotations

import ctypes
import select
import time
from ctypes import c_bool, c_char_p, c_int, c_uint32, c_uint64, c_void_p

import dbus

# `libei.h`'s names.
CAPABILITY_KEYBOARD = 1 << 2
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
    "ei_device_frame": (None, [c_void_p, c_uint64]),
    "ei_now": (c_uint64, [c_void_p]),
}

# Linux's key codes (`input-event-codes.h`), on the US layout the session's compositor starts with.
CODES = {
    "Escape": 1,
    "Backspace": 14,
    "Tab": 15,
    "Return": 28,
    "Control": 29,
    "Shift": 42,
    "Alt": 56,
    "Space": 57,
    "F10": 68,
    "Home": 102,
    "Up": 103,
    "Left": 105,
    "Right": 106,
    "End": 107,
    "Down": 108,
}
ROWS = ((2, "1234567890-="), (16, "qwertyuiop[]"), (30, "asdfghjkl;'`"), (43, "\\zxcvbnm,./"))
PLAIN = {" ": 57} | {
    character: first + place for first, row in ROWS for place, character in enumerate(row)
}
SHIFTED = dict(zip('!@#$%^&*()_+{}:"~|<>?', "1234567890-=[];'`\\,./", strict=True))

# How long a key is held, and the pause after it, as short as KWin still tells apart.
KEY_SECONDS = 0.012


class Keyboard:
    def __init__(self, bus: dbus.Bus, client: str):
        """A keyboard for the client KWin knows as `client`."""
        self.ei = ctypes.CDLL("libei.so.1")
        for name, (result, arguments) in FUNCTIONS.items():
            function = getattr(self.ei, name)
            function.restype, function.argtypes = result, arguments
        server = dbus.Interface(
            bus.get_object("org.freedesktop.a11y.Manager", "/org/kde/KWin/EIS/RemoteDesktop"),
            "org.kde.KWin.EIS.RemoteDesktop",
        )
        # 1 asks for a keyboard and nothing else. KWin takes the keyboard away with the cookie.
        descriptor, self.cookie = server.connectToEIS(dbus.Int32(1))
        self.context = self.ei.ei_new_sender(None)
        self.ei.ei_configure_name(self.context, client.encode())
        if self.ei.ei_setup_backend_fd(self.context, descriptor.take()) != 0:
            raise RuntimeError("KWin's emulated input server refused the connection")
        self.device = None
        end = time.monotonic() + 10
        while self.device is None:
            if time.monotonic() > end:
                raise RuntimeError("KWin gave no keyboard")
            select.select([self.ei.ei_get_fd(self.context)], [], [], 0.5)
            self._read()
        time.sleep(0.2)

    def _read(self) -> None:
        self.ei.ei_dispatch(self.context)
        while event := self.ei.ei_get_event(self.context):
            kind = self.ei.ei_event_get_type(event)
            if kind == EVENT_SEAT_ADDED:
                seat = c_void_p(self.ei.ei_event_get_seat(event))
                self.ei.ei_seat_bind_capabilities(seat, c_int(CAPABILITY_KEYBOARD), None)
            elif kind == EVENT_DEVICE_RESUMED:
                device = self.ei.ei_event_get_device(event)
                if self.ei.ei_device_has_capability(device, CAPABILITY_KEYBOARD):
                    self.device = self.ei.ei_device_ref(device)
                    self.ei.ei_device_start_emulating(self.device, 1)
            elif kind == EVENT_DISCONNECT:
                raise RuntimeError("KWin closed the keyboard")
            self.ei.ei_event_unref(event)

    def _key(self, code: int, down: bool) -> None:
        self.ei.ei_device_keyboard_key(self.device, code, down)
        self.ei.ei_device_frame(self.device, self.ei.ei_now(self.context))
        time.sleep(KEY_SECONDS)
        self._read()

    def press(self, chord: str) -> None:
        """Presses `chord`: a key by its name, after the modifiers held with it, as `Shift+Tab`."""
        codes = [CODES.get(key) or PLAIN[key.lower()] for key in chord.split("+")]
        for code in codes:
            self._key(code, True)
        for code in reversed(codes):
            self._key(code, False)

    def type(self, text: str) -> None:
        for character in text:
            shift = character in SHIFTED or character.isupper()
            code = PLAIN[SHIFTED.get(character, character.lower())]
            if shift:
                self._key(CODES["Shift"], True)
            self._key(code, True)
            self._key(code, False)
            if shift:
                self._key(CODES["Shift"], False)
