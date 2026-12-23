"""The app's windows as the compositor has them, asked through KWin's scripts: what KWin maps is
what a person sees, and a window the app hides is unmapped, so KWin no longer lists it. Each
question is a script KWin loads and runs once, which calls the check's object (`services.Answers`)
back with its answer."""

from __future__ import annotations

import itertools
import json
from dataclasses import dataclass

import dbus
from desktop import Desktop
from sandbox import RUN
from services import CHECK, Answers

KWIN = "org.kde.KWin"

# What every question may ask of: the app's windows, known by its id, which is its Wayland app id.
PREAMBLE = """const ours = () => workspace.windowList()
    .filter((window) => window.desktopFileName == APP_ID || window.resourceClass == APP_ID);
"""


@dataclass
class Window:
    caption: str
    active: bool
    minimized: bool


@dataclass
class Rect:
    x: float
    y: float
    width: float
    height: float


@dataclass
class Placed:
    """Where a window is on the compositor's output."""

    # What is drawn as the window, without a shadow it draws itself.
    frame: Rect
    # Its whole surface, the shadow among it, from whose corner its own coordinates run.
    buffer: Rect


class Windows:
    def __init__(self, desktop: Desktop, answers: Answers, app_id: str):
        self.desktop, self.answers, self.app_id = desktop, answers, app_id
        # Not introspected: KWin's `loadScript` has two signatures, and the one-argument one would
        # be taken.
        self.scripting = dbus.Interface(
            desktop.bus.get_object(KWIN, "/Scripting", introspect=False), "org.kde.kwin.Scripting"
        )
        self.asked = itertools.count()
        (RUN / "kwin").mkdir(exist_ok=True)

    def _ask(self, question: str) -> object:
        """What `question`, a JavaScript expression over KWin's `workspace`, comes to, read as
        JSON."""
        asked = f"aspen-check-{next(self.asked)}"
        script = RUN / "kwin" / f"{asked}.js"
        script.write_text(
            f"const APP_ID = {json.dumps(self.app_id)};\n{PREAMBLE}"
            f'callDBus("{CHECK}", "/", "{CHECK}", "Answer", "{asked}",\n'
            f"    JSON.stringify({question}));\n"
        )
        number = self.scripting.loadScript(str(script), asked)
        loaded = self.desktop.bus.get_object(KWIN, f"/Scripting/Script{number}", introspect=False)
        dbus.Interface(loaded, "org.kde.kwin.Script").run()
        try:
            self.desktop.until(f"KWin's answer to {asked}", lambda: asked in self.answers.answers)
        finally:
            self.scripting.unloadScript(asked)
        return json.loads(self.answers.answers.pop(asked))

    def shown(self) -> list[Window]:
        """The app's windows KWin shows."""
        listed = """ours().map((window) => ({
            caption: window.caption,
            active: window.active,
            minimized: window.minimized,
        }))"""
        return [Window(**window) for window in self._ask(listed)]

    def placed(self) -> Placed:
        """Where the app's one window is; fails on none or more."""
        rect = "(r) => ({x: r.x, y: r.y, width: r.width, height: r.height})"
        listed = self._ask(
            f"""ours().map((window) => ({{
                frame: ({rect})(window.frameGeometry),
                buffer: ({rect})(window.bufferGeometry),
            }}))"""
        )
        if len(listed) != 1:
            raise LookupError(f"the app has {len(listed)} windows, not one")
        return Placed(Rect(**listed[0]["frame"]), Rect(**listed[0]["buffer"]))

    def place(self, frame: Rect) -> None:
        """Moves and sizes the app's windows to `frame`, as a person dragging them would."""
        self._ask(
            f"""(() => {{
                ours().forEach((window) => {{
                    window.frameGeometry = {{
                        x: {frame.x}, y: {frame.y}, width: {frame.width}, height: {frame.height},
                    }};
                }});
                return true;
            }})()"""
        )

    def close(self) -> int:
        """Asks each of the app's windows to close, as its title bar's close button does, and
        answers how many were asked."""
        return self._ask(
            """(() => {
                const closing = ours();
                closing.forEach((window) => window.closeWindow());
                return closing.length;
            })()"""
        )
