#!/usr/bin/env python3
"""Checks the desktop app under a finger, on a Linux machine whose only pointing device is a
touchscreen, once on Wayland and once on X11 (through Xwayland).

    python3 client/gpui/desktop/linux/touch/check.py <origin> <directory> [--app PATH]

`<origin>` is a deployment on loopback that lets anyone register, which it registers a person on;
`<directory>` takes `transcript.txt`, what each screen did, and each program's log; and the app is
a build that signs in over plain HTTP (`cargo build --release -p aspen-desktop --features
loopback-http`), `target/release/aspen-desktop` unless `--app` names another.

The desktop is one of its own, in a sandbox (`nested/sandbox.py`): KWin with no screen, on a D-Bus
session of its own, with Xwayland, and a keyboard and a touchscreen only it hears
(`nested/touchscreen.py`), and no pointer. Nothing reaches the desktop it is started from: no
window, no key, no touch. It finds what to touch through AT-SPI, whose positions are the window's,
and where the window is through KWin's scripts (`shell/windows.py`).

For each display server (`SERVERS`) the screens (`SCREENS`) run in their order, each on what the
one before left, and each fails when the behaviour it is named for is missing:

- `starting`: the app signs in, by keys. With no pointer attached it is touch-only, which its
  messages say: each is pressed and held for its actions.
- `tapping`: a tap on Settings opens it, filling the window edge to edge as it does only
  touch-only, and a tap on its close button closes it.
- `holding`: a finger held on a message opens its actions in a sheet.
- `scrolling`: a finger dragged down the messages scrolls back through them, following the
  finger, and selects none of their text.
- `moving`: a finger dragged along the title bar moves the window with it.
- `resizing`: a finger dragged outward from the window's edge widens it.

What it needs is in `NEEDS`. Where something is missing it says what, and exits 0 having checked
nothing, unless `ASPEN_TOUCH_REQUIRED` is set, which makes that a failure.
"""

from __future__ import annotations

import argparse
import dataclasses
import importlib.util
import json
import os
import shutil
import signal
import subprocess
import sys
import time
import warnings
from collections.abc import Callable
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "nested"), str(HERE.parent / "shell")]
import people  # noqa: E402
import sandbox  # noqa: E402

REQUIRED_VARIABLE = "ASPEN_TOUCH_REQUIRED"
INSIDE = "--inside"
# The app's id on the desktop (`APP_ID` in `desktop/src/main.rs`), by which KWin knows its window.
APP_ID = "aspen-gpui"
CATALOGUE = Path("client/packages/app/src/i18n/locales/en.json")
# The messages of the channel scrolled, numbered from three digits so that none's name begins
# with another's.
FIRST, MESSAGES = 101, 80
# How long a finger is held for a long press: GPUI's threshold is half a second.
HELD = 1.0
# How far, in the compositor's pixels, a window under a finger may land from where the finger took
# it: short by the 8 pixels the finger goes before GPUI tells a drag from a tap, which the window
# does not follow, and off either way by the compositor's rounding.
SLACK = 12

NEEDS: dict[str, Callable[[], bool]] = {
    "bubblewrap (bwrap)": lambda: shutil.which("bwrap") is not None,
    "D-Bus (dbus-run-session)": lambda: shutil.which("dbus-run-session") is not None,
    "KWin 6 (kwin_wayland)": lambda: shutil.which("kwin_wayland") is not None,
    "Xwayland": lambda: shutil.which("Xwayland") is not None,
    "libei": lambda: _library("libei.so.1"),
    "AT-SPI (at-spi-bus-launcher)": lambda: sandbox.bus_launcher() is not None,
    "Python's dbus and gi modules": lambda: all(
        importlib.util.find_spec(module) for module in ("dbus", "gi")
    ),
}


def _library(name: str) -> bool:
    import ctypes

    try:
        ctypes.CDLL(name)
    except OSError:
        return False
    return True


@dataclasses.dataclass
class World:
    """What the app signs in to, for the sandbox to read."""

    origin: str
    name: str
    password: str
    community: str
    channel: str
    catalogue: str


def make(origin: str, repository: Path) -> World:
    """`Maya Reed`, whom the app signs in as, with a community whose one channel holds more
    messages than a window shows."""
    tag = str(time.time_ns())[-10:-3]
    maya = people.Person(origin, people.device(origin), f"maya{tag}", "Maya Reed")
    community = maya.call("POST", "/communities", {"name": "Aspen Grove"})
    body = {"community": community["id"], "name": "talk", "sortIndex": 1, "ty": "text"}
    channel = maya.call("POST", "/channels", body)["id"]
    for number in range(FIRST, FIRST + MESSAGES):
        maya.post(channel, f"Line {number} of the long talk")
    return World(
        origin,
        maya.name,
        people.PASSWORD,
        "Aspen Grove",
        "talk",
        str(repository / CATALOGUE),
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.partition("\n\n")[0])
    parser.add_argument("origin")
    parser.add_argument("directory", type=Path)
    target = Path(os.environ.get("CARGO_TARGET_DIR", HERE.parents[2] / "target"))
    parser.add_argument("--app", type=Path, default=target / "release" / "aspen-desktop")
    given = parser.parse_args()
    if missing := [what for what, there in NEEDS.items() if not there()]:
        print(f"checked nothing: this machine lacks {', '.join(missing)}")
        return 1 if REQUIRED_VARIABLE in os.environ else 0
    app = given.app.resolve()
    if not app.exists():
        parser.error(f"no app at {app}")

    began = time.monotonic()
    run = given.directory.resolve()
    shutil.rmtree(run / "home", ignore_errors=True)
    run.mkdir(parents=True, exist_ok=True)
    repository = HERE.parents[4]
    world = make(given.origin.rstrip("/"), repository)
    (run / "world.json").write_text(json.dumps(dataclasses.asdict(world)))
    inside = [sys.executable, str(sandbox.LINUX / "touch" / "check.py"), INSIDE, str(app)]
    # The app finds its helpers beside it, and its fonts in the repository it was built in.
    built_in = next((at for at in app.parents if (at / ".git").exists()), repository)
    binds = sorted({repository, built_in, app.parent})
    command = sandbox.command(run, binds, inside)
    status = subprocess.run(command, stdin=subprocess.DEVNULL).returncode
    print(f"{time.monotonic() - began:.0f} s; the transcript is {run / 'transcript.txt'}")
    return status


@dataclasses.dataclass
class Box:
    """Where something is on the compositor's output."""

    x: float
    y: float
    width: float
    height: float

    @property
    def middle(self) -> tuple[float, float]:
        return (self.x + self.width / 2, self.y + self.height / 2)


class Check:
    """The app on a desktop whose only pointing device is a touchscreen, with what the screens
    found wrong."""

    def __init__(self, app: Path, world: World):
        import dbus.mainloop.glib

        # The check's object, which KWin's scripts answer, is served on GLib's main loop, which
        # the desktop runs while it waits.
        dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
        from desktop import Desktop
        from services import Answers
        from touchscreen import Touchscreen
        from windows import Windows

        self.world = world
        self.strings = json.loads(Path(world.catalogue).read_text())
        self.faults: list[str] = []
        self.screen = ""
        self.server = ""
        self.desktop = Desktop(app, "aspen-touch-check", xwayland=True)
        self.touchscreen = Touchscreen(self.desktop.bus, "aspen-touch-check")
        self.windows = Windows(self.desktop, Answers(self.desktop.bus), APP_ID)
        self._accessible()

    def _accessible(self) -> None:
        """Turns on the app's accessibility tree, as a screen reader starting does, so what to
        touch can be found."""
        import dbus

        bus = self.desktop.bus.get_object("org.a11y.Bus", "/org/a11y/bus")
        dbus.Interface(bus, "org.freedesktop.DBus.Properties").Set(
            "org.a11y.Status", "IsEnabled", dbus.Boolean(True)
        )
        self.desktop.follow_focus()

    def fault(self, what: str) -> None:
        self.faults.append(f"{self.server} {self.screen}: {what}")
        self.desktop.note(f"    FAULT {what}")

    def note(self, line: str) -> None:
        self.desktop.note(f"    {line}")

    # Where things are.

    def placed(self):
        return self.windows.placed()

    def box(self, node) -> Box:
        """Where `node` is on the output: its place in the window, from the corner of the
        window's surface, which KWin places."""
        from gi.repository import Atspi

        extents = node.get_extents(Atspi.CoordType.WINDOW)
        buffer = self.placed().buffer
        return Box(buffer.x + extents.x, buffer.y + extents.y, extents.width, extents.height)

    def wait_for(self, what: str, found: Callable[[], object], within: float = 10):
        """What `found` gives once it gives something, waiting up to `within` seconds."""
        end = time.monotonic() + within
        while not (value := found()):
            if time.monotonic() > end:
                raise LookupError(f"{what} never came")
            self.desktop.listen(0.1)
        return value

    def named(self, name: str, role: str | None = None):
        """The app's node whose name begins with `name`, of `role` if given."""

        def wanted(node) -> bool:
            return (node.get_name() or "").startswith(name) and role in (
                None,
                node.get_role_name(),
            )

        return self.desktop.first(wanted)

    def message(self, number: int):
        """The row of the channel's message `number`: the outermost node named with its text,
        the row being named by everything in it."""
        said = f"Line {number} of the long talk"
        found = None
        for node in self.desktop.every(lambda node: said in (node.get_name() or "")):
            found = node
        return found

    # Touches, each noted.

    def tap(self, node, what: str) -> None:
        at = self.box(node).middle
        self.touchscreen.tap(at)
        self.desktop.listen(0.3)
        self.note(f"tapped {what} at {at[0]:.0f}, {at[1]:.0f}")

    def drag(self, start: tuple[float, float], end: tuple[float, float], what: str) -> None:
        self.touchscreen.drag(start, end, 0.6, settle=0.3)
        self.desktop.listen(0.5)
        self.note(
            f"dragged {what} from {start[0]:.0f}, {start[1]:.0f} to {end[0]:.0f}, {end[1]:.0f}"
        )

    # Keys and the accessibility tree, for signing in.

    def reach(self, name: str) -> None:
        """Presses Tab until focus is on a control whose name begins with `name`."""
        passed: list[str] = []
        for _ in range(60):
            node = self.desktop.focused()
            if node is not None:
                if (node.get_name() or "").startswith(name):
                    return
                passed.append(f"{node.get_role_name()} {node.get_name()!r}")
            self.desktop.step("Tab")
        raise LookupError(f"Tab never reached {name!r}; it passed {', '.join(passed)}")

    def press(self, key: str) -> None:
        self.desktop.keyboard.press(key)
        self.desktop.listen(0.2)

    def type(self, text: str) -> None:
        self.desktop.keyboard.type(text)
        self.desktop.listen(0.2)


def starting(check: Check) -> None:
    desktop, world = check.desktop, check.world
    environment = desktop.x11_environment() if check.server == "x11" else {}
    profile = sandbox.RUN / "home" / f"profile-{check.server}"
    desktop.start(
        "app",
        str(desktop.app),
        ASPEN_DESKTOP_USER_DATA=str(profile),
        RUST_BACKTRACE="1",
        RUST_LOG="info,zbus=warn,tracing::span=warn",
        **environment,
    )
    check.wait_for("the app's window", lambda: check.windows.shown(), 60)
    check.wait_for("the app's first screen", lambda: desktop.focused() is not None, 60)
    # Room around the window to move it into and to widen it.
    from windows import Rect

    check.windows.place(Rect(100, 80, 900, 640))
    check.reach("Yes")
    check.press("Return")
    # No service keeps secrets in the sandbox, so the app asks whether to go on without one.
    check.reach("Continue without saving")
    check.press("Return")
    check.reach("Deployment URL")
    check.type(world.origin)
    check.press("Return")
    check.reach("Username")
    check.type(world.name)
    check.press("Tab")
    check.type(world.password)
    check.press("Return")
    community = check.wait_for(
        "the communities", lambda: desktop.find(world.community, "link"), 30
    )
    check.tap(community, f"the community {world.community}")
    channel = check.wait_for(f"#{world.channel}", lambda: check.named(world.channel, "link"))
    check.tap(channel, f"#{world.channel}")
    last = FIRST + MESSAGES - 1
    row = check.wait_for(f"message {last}", lambda: check.message(last), 20)
    described = row.get_description() or ""
    held = check.strings["longPressForActions"]
    check.note(f"message {last} is described as {described!r}")
    if described != held:
        check.fault(
            f"with only a touchscreen and a keyboard attached, a message is described as "
            f"{described!r}, not {held!r}: the app is not touch-only"
        )


def tapping(check: Check) -> None:
    title = check.strings["settings"]["title"]
    opener = check.wait_for("Settings' button", lambda: check.named(title, "button"))
    check.tap(opener, "Settings")
    settings = check.wait_for("Settings", lambda: check.named(title, "dialog"))
    frame, shown = check.placed().frame, check.box(settings)
    check.note(f"Settings is {shown}, in a window framed {frame}")
    if abs(shown.x - frame.x) > 2 or abs(shown.x + shown.width - frame.x - frame.width) > 2:
        check.fault(f"Settings does not fill the window edge to edge: {shown} in {frame}")
    close = check.wait_for(
        "Settings' close button",
        lambda: check.named(check.strings["close"], "button"),
    )
    check.tap(close, "Settings' close button")
    try:
        check.wait_for("Settings closed", lambda: check.named(title, "dialog") is None)
    except LookupError as error:
        check.fault(str(error))
        check.press("Escape")


def scrolling(check: Check) -> None:
    last = FIRST + MESSAGES - 1
    watched = last - 4
    row = check.wait_for(f"message {watched}", lambda: check.message(watched))
    before = check.box(row)
    start = before.middle
    distance = 240
    check.drag(start, (start[0], start[1] + distance), f"message {watched} down")
    row = check.wait_for(f"message {watched}", lambda: check.message(watched))
    after = check.box(row)
    moved = after.y - before.y
    check.note(f"message {watched} moved {moved:.0f} px under a finger moved {distance}")
    if moved < distance / 2:
        check.fault(f"a finger dragged {distance} px down the messages moved them {moved:.0f} px")
    selected = selections(row)
    if selected:
        check.fault(f"dragging over a message selected its text: {selected}")


def selections(node) -> list[str]:
    """The text selected within `node` and what it holds, as AT-SPI's Text gives it."""
    from gi.repository import Atspi

    found = []
    stack = [node]
    while stack:
        here = stack.pop()
        if "Text" in here.get_interfaces():
            for at in range(Atspi.Text.get_n_selections(here)):
                bounds = Atspi.Text.get_selection(here, at)
                if bounds.end_offset > bounds.start_offset:
                    found.append(
                        Atspi.Text.get_text(here, bounds.start_offset, bounds.end_offset)
                    )
        stack.extend(
            child
            for at in range(here.get_child_count())
            if (child := here.get_child_at_index(at)) is not None
        )
    return found


def holding(check: Check) -> None:
    # Clear of the composer, which the last few rows can lie behind.
    held = FIRST + MESSAGES - 5
    row = check.wait_for(f"message {held}", lambda: check.message(held))
    at = check.box(row).middle
    check.touchscreen.hold(at, HELD)
    check.note(f"held a finger on message {held} for {HELD} s at {at[0]:.0f}, {at[1]:.0f}")
    label = check.strings["messageActionsLabel"]
    try:
        check.wait_for("the message's actions", lambda: check.named(label, "dialog"), 5)
    except LookupError:
        check.fault(f"a finger held on a message for {HELD} s opened no {label!r}")
        return
    check.press("Escape")
    check.wait_for("the actions put away", lambda: check.named(label, "dialog") is None)


def moving(check: Check) -> None:
    frame = check.placed().frame
    # On the bar, clear of its title in the middle and its buttons at the end.
    start = (frame.x + frame.width * 0.3, frame.y + 14)
    by = (120, 90)
    check.drag(start, (start[0] + by[0], start[1] + by[1]), "the title bar")
    after = check.placed().frame
    moved = (after.x - frame.x, after.y - frame.y)
    check.note(f"the window moved by {moved[0]:.0f}, {moved[1]:.0f}, from {frame} to {after}")
    if abs(moved[0] - by[0]) > SLACK or abs(moved[1] - by[1]) > SLACK:
        check.fault(f"a finger moved {by} along the title bar moved the window {moved}")
    if (after.width, after.height) != (frame.width, frame.height):
        check.fault(f"moving the window resized it from {frame} to {after}")


def resizing(check: Check) -> None:
    frame = check.placed().frame
    # Outside the frame's right edge, on the shadow the window draws beside it.
    start = (frame.x + frame.width + 8, frame.y + frame.height / 2)
    by = 100
    check.drag(start, (start[0] + by, start[1]), "the window's right edge")
    after = check.placed().frame
    widened = after.width - frame.width
    check.note(f"the window widened by {widened:.0f}, from {frame} to {after}")
    if abs(widened - by) > SLACK:
        check.fault(
            f"a finger moved {by} px out from the window's right edge widened it {widened:.0f}"
        )
    if (after.x, after.y, after.height) != (frame.x, frame.y, frame.height):
        check.fault(f"widening the window from its right edge moved it from {frame} to {after}")


SCREENS: dict[str, Callable[[Check], None]] = {
    "starting": starting,
    "tapping": tapping,
    "holding": holding,
    "scrolling": scrolling,
    "moving": moving,
    "resizing": resizing,
}
SERVERS = ("wayland", "x11")


def ended(check: Check) -> None:
    """Ends the app, as the session's end does, for the next display server's launch."""
    if "app" not in check.desktop.children:
        return
    check.desktop.children["app"].send_signal(signal.SIGTERM)
    if check.desktop.ended("app", 10) is None:
        check.desktop.children["app"].kill()
        check.desktop.ended("app")
        check.fault("SIGTERM left the app running")


def inside(app: Path) -> int:
    import dbus
    from gi.repository import GLib

    failures = (LookupError, TimeoutError, RuntimeError, dbus.DBusException, GLib.Error)
    world = World(**json.loads((sandbox.RUN / "world.json").read_text()))
    check = Check(app, world)
    try:
        for server in SERVERS:
            check.server = server
            for name, screen in SCREENS.items():
                check.screen = name
                check.desktop.note(f"== {server} {name}")
                began, faults = time.monotonic(), len(check.faults)
                try:
                    with warnings.catch_warnings():
                        # The names AT-SPI deprecates for ones that follow the language.
                        warnings.simplefilter("ignore", DeprecationWarning)
                        screen(check)
                except failures as error:
                    check.fault(str(error))
                    # Each screen goes on from what the one before left.
                    print(f"{server} {name}: failed, so its later screens are not checked")
                    break
                found = len(check.faults) - faults
                took = time.monotonic() - began
                print(f"{server} {name}: {found or 'no'} faults, {took:.0f} s", flush=True)
            check.screen = "ending"
            ended(check)
    finally:
        check.desktop.close()
    for fault in check.faults:
        print(fault)
    return 1 if check.faults else 0


if __name__ == "__main__":
    if INSIDE in sys.argv:
        sys.exit(inside(Path(sys.argv[2])))
    sys.exit(main())
