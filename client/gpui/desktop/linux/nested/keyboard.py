"""Keys for the session's own compositor, from a keyboard only it hears (`emulated.py`)."""

from __future__ import annotations

import time

import dbus
from emulated import CAPABILITY_KEYBOARD, Emulated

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


class Keyboard(Emulated):
    def __init__(self, bus: dbus.Bus, client: str):
        """A keyboard for the client KWin knows as `client`."""
        super().__init__(bus, client, 1, CAPABILITY_KEYBOARD, "keyboard")

    def _key(self, code: int, down: bool) -> None:
        self.ei.ei_device_keyboard_key(self.device, code, down)
        self.frame()
        time.sleep(KEY_SECONDS)
        self.read()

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
