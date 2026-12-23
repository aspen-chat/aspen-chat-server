"""A touchscreen for the session's own compositor, which only it hears (`emulated.py`). Its
positions are the compositor's, across its whole output, as a touchscreen covering the screen
gives them."""

from __future__ import annotations

import time

import dbus
from emulated import CAPABILITY_TOUCH, Emulated

# How often a moving finger is reported, as a touchscreen does at 60 Hz.
MOTION_SECONDS = 1 / 60

Point = tuple[float, float]


class Touchscreen(Emulated):
    def __init__(self, bus: dbus.Bus, client: str):
        """A touchscreen for the client KWin knows as `client`."""
        super().__init__(bus, client, 4, CAPABILITY_TOUCH, "touchscreen")

    def _send(self) -> None:
        self.frame()
        time.sleep(MOTION_SECONDS)
        self.read()

    def tap(self, at: Point) -> None:
        """A finger put down at `at` and lifted a moment later where it went down."""
        self.hold(at, 0.05)

    def hold(self, at: Point, seconds: float) -> None:
        """A finger kept still at `at` for `seconds`, then lifted."""
        touch = self.ei.ei_device_touch_new(self.device)
        self.ei.ei_touch_down(touch, *at)
        self._send()
        time.sleep(seconds)
        self.ei.ei_touch_up(touch)
        self._send()
        self.ei.ei_touch_unref(touch)

    def drag(self, start: Point, end: Point, seconds: float, settle: float = 0.0) -> None:
        """A finger put down at `start`, moved steadily to `end` over `seconds`, and lifted there
        after resting `settle` seconds, which stops what its motion would fling."""
        touch = self.ei.ei_device_touch_new(self.device)
        self.ei.ei_touch_down(touch, *start)
        self._send()
        steps = max(1, round(seconds / MOTION_SECONDS))
        for step in range(1, steps + 1):
            share = step / steps
            at = (start[0] + (end[0] - start[0]) * share, start[1] + (end[1] - start[1]) * share)
            self.ei.ei_touch_motion(touch, *at)
            self._send()
        time.sleep(settle)
        self.ei.ei_touch_up(touch)
        self._send()
        self.ei.ei_touch_unref(touch)
