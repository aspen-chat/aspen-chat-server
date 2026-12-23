#!/usr/bin/env python3
"""Checks what a blind person hears of the desktop app: drives it with keys while Orca reads it, and
judges by what Orca says.

    python3 client/gpui/desktop/linux/orca/check.py <origin> <directory> [--app PATH] [SCREEN ...]

`<origin>` is a deployment on loopback that lets anyone register, which it registers two people on;
`<directory>` takes the transcript of every key and what it made Orca say, and each program's log;
and the app is a build that signs in over plain HTTP (`cargo build --release -p aspen-desktop
--features loopback-http`), `target/release/aspen-desktop` unless `--app` names another.

On every screen (`SCREENS`, all unless some are named) it goes through each stop of the Tab key and
back with Shift+Tab, with the arrows inside lists, menus, and tabs, and with Tab into each row of a
list that holds its controls as stops only while focus is in it, and fails on a stop where Orca says
nothing, or says it without its name, its description, or the text drawn in it, on a key that leaves
focus on nothing (signing in among them), on a sign-in screen that shows without its first field
focused, on Return that opens something in silence, and on a slider not said by the value drawn
beside it as an arrow moves it. Then it leaves the screen, comes back, and does it again, since what
a screen reader keeps of a screen it has seen can be wrong only on the way back. Each kind of
message, posted through the API, must be said in the words posted, and a hidden spoiler's never.
Settings are gone through again in a language written right to left. Whatever libatspi warns of,
which is what the app sent that it could not take, is a fault too.

Everything runs in a sandbox of its own (`nested/sandbox.py`), on a desktop of its own there
(`nested/desktop.py`): no window opens on the desktop it is started from, no key reaches it, no sound
is made, and an Orca already running is neither heard nor touched.

What it needs is in `NEEDS`. Where something is missing it says what, and exits 0 having checked
nothing, unless `ASPEN_ORCA_REQUIRED` is set, which makes that a failure.
"""

from __future__ import annotations

import argparse
import dataclasses
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import time
import unicodedata
from collections.abc import Callable
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "nested")]
import people  # noqa: E402
import sandbox  # noqa: E402

REQUIRED_VARIABLE = "ASPEN_ORCA_REQUIRED"
INSIDE = "--inside"

# What the check needs, and whether it is there.
NEEDS: dict[str, Callable[[], bool]] = {
    "bubblewrap (bwrap)": lambda: shutil.which("bwrap") is not None,
    "D-Bus (dbus-run-session)": lambda: shutil.which("dbus-run-session") is not None,
    "KWin 6 (kwin_wayland)": lambda: shutil.which("kwin_wayland") is not None,
    "libei": lambda: _library("libei.so.1"),
    "AT-SPI (at-spi-bus-launcher)": lambda: sandbox.bus_launcher() is not None,
    "Python's dbus and gi modules": lambda: all(
        importlib.util.find_spec(module) for module in ("dbus", "gi")
    ),
    "Orca 51 or later": lambda: importlib.util.find_spec("orca.output_recorder") is not None
    if importlib.util.find_spec("orca")
    else False,
    "Speech Dispatcher": lambda: shutil.which("speech-dispatcher") is not None,
}


def _library(name: str) -> bool:
    import ctypes

    try:
        ctypes.CDLL(name)
    except OSError:
        return False
    return True


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.partition("\n\n")[0])
    parser.add_argument("origin")
    parser.add_argument("directory", type=Path)
    target = Path(os.environ.get("CARGO_TARGET_DIR", HERE.parents[2] / "target"))
    parser.add_argument("--app", type=Path, default=target / "release" / "aspen-desktop")
    parser.add_argument("screens", nargs="*", metavar="SCREEN", help=", ".join(SCREENS))
    given = parser.parse_args()
    if unknown := set(given.screens) - set(SCREENS):
        parser.error(f"no such screen: {', '.join(sorted(unknown))}")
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
    world = people.make(given.origin.rstrip("/"))
    (run / "world.json").write_text(json.dumps(dataclasses.asdict(world)))
    inside = [sys.executable, str(sandbox.LINUX / "orca" / "check.py"), INSIDE, str(app)]
    inside += given.screens
    # The app finds its helpers beside it, and its fonts in the repository it was built in.
    built_in = next((at for at in app.parents if (at / ".git").exists()), HERE.parents[4])
    command = sandbox.command(run, sorted({HERE.parents[4], built_in, app.parent}), inside)
    status = subprocess.run(command, stdin=subprocess.DEVNULL).returncode
    print(f"{time.monotonic() - began:.0f} s; the transcript is {run / 'transcript.txt'}")
    return status


class Check:
    """Goes about the app as a person using Orca does, keeping what they would find wrong."""

    def __init__(self, session, world: people.World):
        self.session, self.world = session, world
        self.screen = ""
        self.faults: list[str] = []
        # Each stop a key moved focus to, with what Orca said of it.
        self.heard_of: list[tuple[session_module.Stop, str]] = []

    def fault(self, what: str) -> None:
        self.faults.append(f"{self.screen}: {what}")
        self.session.note(f"    FAULT {what}")

    def heard(self, heard) -> bool:
        """Judges what a key that moved focus made Orca say. False where focus is on nothing."""
        if heard.stop is None or heard.stop.nowhere:
            self.fault(f"{heard.key} left focus on nothing (Orca: {heard.text!r})")
            return False
        if not heard.moved:
            return True
        if not heard.said:
            self.fault(f"{heard.key} to {heard.stop} said nothing")
            return True
        self.heard_of.append((heard.stop, heard.text))
        for text in (heard.stop.name, *heard.stop.text):
            if missing := session_module.lacks(heard.text, text):
                self.fault(
                    f"{heard.key} to {heard.stop} was said as {heard.text!r}, "
                    f"without {' '.join(missing)!r}"
                )
                break
        if missing := session_module.lacks(heard.text, heard.stop.description):
            self.fault(
                f"{heard.key} to {heard.stop} was said as {heard.text!r}, without its "
                f"description's {' '.join(missing)!r}"
            )
        return True

    # Roles whose siblings the arrows move among, with the arrow that goes on and the one back.
    ARROWS = {
        "link": ("Down", "Up"),
        "article": ("Up", "Down"),
        "radio button": ("Down", "Up"),
        "menu": ("Down", "Up"),
        "menu item": ("Down", "Up"),
        "check menu item": ("Down", "Up"),
        "radio menu item": ("Down", "Up"),
        "list item": ("Down", "Up"),
    }
    # Messages are many, and each kind has a check of its own (`messages`).
    MOST_MESSAGES = 8
    MOST_STOPS = 160
    # What is dragged by a pointer, no stop of Tab on the screen or in its row: the keys that move
    # a row are pressed on the row.
    NOT_STOPS = ("button 'Drag ",)

    def arrows(self, stop) -> set[str]:
        """Goes from `stop` as far as the arrows go one way, then as far as they go the other, past
        `stop`, and answers what they came to. A list that goes round is gone round once each way."""
        reached = {stop.path}
        if stop.role not in self.ARROWS:
            return reached
        most = self.MOST_MESSAGES if stop.role == "article" else self.MOST_STOPS
        reached |= self.into_row(stop)
        for key in self.ARROWS[stop.role]:
            start = self.session.stop()
            this_way = {start.path} if start else set()
            for _ in range(most):
                heard = self.session.press(key)
                if not self.heard(heard) or not heard.moved or heard.stop.path in this_way:
                    break
                this_way.add(heard.stop.path)
                reached |= self.into_row(heard.stop)
            reached |= this_way
        return reached

    def into_row(self, row) -> set[str]:
        """Goes with Tab through the controls of `row`, a row of a list that holds them as stops
        only while focus is in it (an item, or a link of the channel list), as a person reaches
        them, then back to `row` with Shift+Tab, and answers what Tab came to; fails on a control
        in it Tab did not come to. The messages of a channel, articles of no list, are gone through
        by `messages`."""
        listed = row.role in ("list item", "link") or (
            row.role == "article" and self.session.parent_role() == "list item"
        )
        beneath = self.session.controls_beneath() if listed else {}
        controls = {
            path: control
            for path, control in beneath.items()
            if not control.startswith(self.NOT_STOPS)
        }
        if not controls:
            return set()
        came: set[str] = set()
        for _ in range(self.MOST_STOPS):
            heard = self.session.press("Tab")
            # Tab goes round a popover, back to the row.
            if not self.heard(heard) or heard.stop.path in (row.path, *came):
                break
            if not self.session.within(row.path):
                break
            came.add(heard.stop.path)
        for path, control in controls.items():
            if path not in came:
                self.fault(f"Tab from {row} never came to {control} in it")
        self.reach(row.name, "Shift+Tab", row.role)
        return came

    def slide(self, stop) -> None:
        """Moves a slider a step and back, holding that Orca says each value as it is drawn beside
        the slider: a slider over uneven steps (sizes, zoom) is said by its value, not by its
        step."""
        moved = 0
        for key in ("Right", "Left", "Right"):
            heard = self.session.press(key)
            if not heard.said:
                # At its end, where this key does nothing; the other one moves it.
                continue
            shown = self.session.beside()
            if missing := session_module.lacks(heard.text, " ".join(shown)):
                self.fault(
                    f"{key} on {stop} was said as {heard.text!r}, not as it shows: "
                    f"{' '.join(missing)!r}"
                )
            moved += 1 if key == "Right" else -1
            if moved == 0:
                return

    def walk(self) -> None:
        """Goes through the screen's stops, and through those of each tab beside the one shown."""
        tab = self.around()
        if tab is None:
            return
        shown, name = {tab.path}, tab.name
        for on, back in (("Down", "Up"), ("Right", "Left")):
            for key in (on, back):
                while True:
                    self.reach(name, "Shift+Tab", "page tab")
                    heard = self.session.press(key)
                    if not self.heard(heard) or not heard.moved:
                        break
                    name = heard.stop.name
                    # The tabs go round: past the last is the first again.
                    if heard.stop.path in shown:
                        break
                    shown.add(heard.stop.path)
                    if not self.session.selected():
                        # Tabs whose panels are read when shown are shown by Return.
                        self.heard(self.session.press("Return", begins_within=2.0))
                    self.around()
            if len(shown) > 1:
                break
        for path, stop in self.session.pressable().items():
            if stop.startswith("page tab") and path not in shown:
                self.fault(f"no key came to {stop}")

    def around(self):
        """Goes through what is shown with Tab, from where focus is until it is there again, and
        back with Shift+Tab, and holds that a key came to every control there is but the tabs.
        Answers the tab it passed, if any. A control is known by its place in the tree, so one that
        moved while the keys went round (a member gone offline moves to another list) is judged only
        where it was both before and after."""
        before = self.session.pressable()
        reached: set[str] = set()
        # What the arrows came to: a group of radio buttons, say, is gone through from the first
        # of it Tab comes to, and the next group from its own.
        arrowed: set[str] = set()
        tab = None
        for key in ("Tab", "Shift+Tab"):
            start = self.session.stop()
            seen: set[str] = {start.path} if start else set()
            reached |= seen
            tab = start if start and start.role == "page tab" else tab
            for _ in range(self.MOST_STOPS):
                heard = self.session.press(key)
                if not self.heard(heard) or not heard.moved:
                    break
                reached.add(heard.stop.path)
                if heard.stop.role == "page tab":
                    tab = heard.stop
                elif key == "Tab" and heard.stop.path not in arrowed:
                    arrowed |= self.arrows(heard.stop)
                    reached |= arrowed
                if key == "Tab" and heard.stop.role == "slider":
                    self.slide(heard.stop)
                if heard.stop.path in seen:
                    break
                seen.add(heard.stop.path)
            else:
                self.fault(f"{key} never came round in {self.MOST_STOPS} stops")
        unreached = [
            stop
            for path, stop in self.session.pressable().items()
            if path in before
            and path not in reached
            and not stop.startswith(("page tab", *self.NOT_STOPS))
        ]
        for stop in unreached:
            self.fault(f"no key came to {stop}")
        if unreached:
            self.session.note(f"    modal: {self.session.modal()}")
        return tab

    def reach(self, name: str, key: str = "Tab", role: str | None = None) -> None:
        """Presses `key` until focus is on a control named `name`, in whole or from its start."""
        passed: list[str] = []
        for _ in range(self.MOST_STOPS):
            stop = self.session.stop()
            if stop and stop.name.startswith(name) and role in (None, stop.role):
                self.session.hear(0.1)
                return
            passed.append(str(stop))
            self.session.step(key)
        raise LookupError(f"{key} never reached {name!r}; it passed {', '.join(passed)}")

    def reach_link(self, name: str) -> None:
        """Goes to the link named `name` as a person does where a list of links is one stop of Tab:
        to the list, then through it by the arrows. A link in a row of its own is one of the row's
        controls, which Tab goes on past."""
        passed: list[str] = []

        def there() -> bool:
            stop = self.session.stop()
            passed.append(str(stop))
            return stop is not None and stop.role == "link" and stop.name.startswith(name)

        def through(arrow: str) -> int:
            """Goes on by `arrow` until it is there, or to the list's end, and counts the links."""
            for gone in range(self.MOST_STOPS):
                if there() or not self.session.step(arrow):
                    return gone
            raise LookupError(f"{arrow} never came to the end of a list of links")

        for _ in range(self.MOST_STOPS):
            stop = self.session.stop()
            if stop is not None and stop.role == "link" and not self.session.in_a_row():
                below = through("Down")
                if not there():
                    above = through("Up") - below
                if there():
                    self.session.hear(0.1)
                    return
                for _ in range(above):
                    self.session.step("Down")
            self.session.step("Tab")
        raise LookupError(f"no key reached the link {name!r}; they passed {', '.join(passed)}")

    def activate(self, name: str, role: str | None = None, key: str = "Tab"):
        """Goes to the control named `name` and presses Return on it, and judges where that led."""
        if role == "link":
            self.reach_link(name)
        else:
            self.reach(name, key, role)
        heard = self.session.press("Return", begins_within=2.0)
        self.heard(heard)
        return heard

    def dismiss(self) -> None:
        """Presses Escape, which gives focus back to somewhere on what is beneath."""
        self.heard(self.session.press("Escape", begins_within=1.5))


def signing_in(check: Check) -> None:
    session, world = check.session, check.world
    session.launch()
    session.until("the app's first screen", lambda: session.stop() is not None, 60)
    session.hear(3.0)
    check.walk()
    check.activate("Yes")
    # No service keeps secrets in the sandbox, so the app asks whether to go on without one.
    check.walk()
    check.activate("Continue without saving")
    # The sign-in screen gives its first field the keyboard as it shows, with no key pressed.
    if (stop := session.stop()) is None or not stop.name.startswith("Deployment URL"):
        check.fault(f"the sign-in screen put focus on {stop}, not on Deployment URL")
    check.walk()
    check.reach("Deployment URL")
    session.type(world.origin)
    session.press("Return", begins_within=5.0)
    check.walk()
    check.reach("Username")
    session.type(world.name)
    check.heard(session.press("Tab"))
    session.type(world.password)
    signed_in = session.press("Return", begins_within=8.0)
    session.until("the communities", lambda: session.finds("Aspen Grove", "link"), 30)
    # The form that had the focus is gone; what takes its place takes the focus, and is heard.
    said = " ".join([signed_in.text, *session.hear(1.0)])
    if (stop := session.stop()) is None or stop.nowhere:
        check.fault(f"signing in left focus on nothing ({stop})")
    elif session_module.lacks(said, stop.name):
        check.fault(f"signing in put focus on {stop} unheard: Orca said {said!r}")


def open_channel(check: Check, name: str) -> None:
    check.activate(name, "link")
    session = check.session
    session.until(f"#{name}", lambda: session.finds(name, "heading"))


def twice(check: Check, screen: Callable[[], None]) -> None:
    """Does `screen` in the channel of messages, then again after leaving it for another."""
    open_channel(check, check.world.channel)
    screen()
    open_channel(check, check.world.elsewhere)
    open_channel(check, check.world.channel)
    screen()


def channel(check: Check) -> None:
    twice(check, check.walk)


# What the list of messages is described by, said on coming into it.
HINT = "arrows move between messages"


def messages(check: Check) -> None:
    twice(check, lambda: _messages(check))


def _messages(check: Check) -> None:
    session = check.session
    check.reach("Message", role="entry")
    coming: list[str] = []
    for _ in range(8):
        heard = session.press("Shift+Tab")
        coming.append(heard.text)
        if heard.stop and heard.stop.role == "article":
            break
    else:
        check.fault("Shift+Tab from the message box reached no message")
        return
    if HINT not in " / ".join(coming):
        check.fault(f"coming into the messages did not say how to move: {coming!r}")
    # Back into the list is where focus last was in it; End goes on to the newest.
    newest = session.press("End")
    check.heard(newest)
    if newest.moved:
        heard = newest
    for posted in reversed(check.world.posted):
        missing = session_module.lacks(heard.text, posted.says)
        if missing or not heard.said:
            check.fault(f"{posted.kind} was said as {heard.text!r}, without {' '.join(missing)!r}")
        if posted.never and posted.never.casefold() in heard.text.casefold():
            check.fault(f"{posted.kind} said {posted.never!r}, which it must not: {heard.text!r}")
        # What is inside it, while focus is in it, then back to the message itself.
        inside = 0
        while True:
            within = session.press("Tab")
            check.heard(within)
            if posted.never and posted.never.casefold() in within.text.casefold():
                check.fault(f"in {posted.kind}, {posted.never!r} was said: {within.text!r}")
            if within.stop is None or not session.within_article():
                break
            inside += 1
        check.reach(heard.stop.name, "Shift+Tab", "article")
        if not inside:
            check.fault(f"Tab from {posted.kind} reached nothing in it")
        heard = session.press("Up")
        check.heard(heard)
        if HINT in heard.text:
            check.fault(f"moving in the messages said again how to move: {heard.text!r}")


def opened(check: Check, name: str, heard) -> None:
    """Holds that pressing the control named `name`, which opens something, was heard to."""
    if not heard.moved and not heard.said:
        check.fault(f"Return on {name!r} opened something in silence")


def emoji_keyboard(check: Check) -> None:
    """The emoji keyboard, docked below the message box beside the page rather than over it: its
    smiley says it is open, Tab goes on into it, and Escape there puts it away and gives the
    message box the focus; twice."""
    session = check.session
    open_channel(check, check.world.channel)
    for _ in range(2):
        heard = check.activate("Insert an emoji")
        if "expanded" not in heard.text:
            check.fault(f"opening the emoji keyboard was said as {heard.text!r}, not as expanded")
        check.walk()
        check.reach("Search emoji", role="entry")
        check.dismiss()
        back = session.stop()
        if back is None or back.role != "entry" or not back.name.startswith("Message"):
            check.fault(f"put away, it gave focus to {back}, not to the message box")
        check.reach("Insert an emoji", "Shift+Tab")


def menu_from_the_channel(name: str) -> Callable[[Check], None]:
    """A menu the button named `name` of a channel opens: gone through by the arrows, which are a
    menu's keys, and closed by Escape, which gives focus back to the button; twice."""

    def screen(check: Check) -> None:
        open_channel(check, check.world.channel)
        for _ in range(2):
            opened(check, name, check.activate(name))
            check.arrows(check.session.stop())
            check.dismiss()
            back = check.session.stop()
            if back is None or not back.name.startswith(name):
                check.fault(f"closed, it gave focus back to {back}, not to {name!r}")

    return screen


def opened_from_the_channel(name: str, key: str = "Tab") -> Callable[[Check], None]:
    """A screen the control named `name` of a channel opens and Escape closes, giving focus back to
    that control: gone through, closed, and gone through again."""

    def screen(check: Check) -> None:
        open_channel(check, check.world.channel)
        for _ in range(2):
            opened(check, name, check.activate(name, key=key))
            check.walk()
            check.dismiss()
            back = check.session.stop()
            if back is None or not back.name.startswith(name):
                check.fault(f"closed, it gave focus back to {back}, not to {name!r}")

    return screen


def member_picker(check: Check) -> None:
    """Search's From, a combo box whose list is drawn beside it: Down and Up go through its options,
    each said as they come to it, and Return chooses the one they came to, giving focus back to the
    box; twice."""
    session = check.session
    open_channel(check, check.world.channel)
    for _ in range(2):
        opened(check, "Search messages", check.activate("Search messages"))
        check.reach("From", role="combo box")
        came: list[str] = []
        for key in ("Down", "Down", "Up"):
            heard = session.press(key)
            if check.heard(heard) and not heard.moved:
                check.fault(f"{key} in From's list came to no option (Orca: {heard.text!r})")
            came.append(heard.stop.path if heard.stop else "")
        if came[0] != came[2] or came[0] == came[1]:
            check.fault(f"Down, Down, and Up in From's list came to {came!r}")
        chosen = session.press("Return")
        check.heard(chosen)
        if chosen.stop is None or not chosen.stop.name.startswith("From"):
            check.fault(f"choosing in From's list gave focus to {chosen.stop}, not to From")
        check.dismiss()


# What `ar-XB` begins each word with: U+202E RIGHT-TO-LEFT OVERRIDE.
RIGHT_TO_LEFT = "\u202e"


def plain(text: str) -> str:
    """`text` without the marks that order it (`ar-XB`'s overrides among them), as it is read."""
    return "".join(c for c in text if unicodedata.category(c) != "Cf")


def settings_right_to_left(check: Check) -> None:
    """Settings while the language shown is `ar-XB`, every word set right to left and the app laid
    out from the right, chosen on another device as they are open: gone through, the Zoom slider
    and its description heard among the rest."""
    session, world = check.session, check.world
    open_channel(check, world.channel)
    check.activate("Settings")
    world.prefer(language="ar-XB")
    try:
        try:
            session.until(
                "Settings right to left",
                lambda: any(RIGHT_TO_LEFT in name for name in session.names("page tab")),
                40,
            )
        except TimeoutError:
            session.note(f"    the tabs: {session.names('page tab')!r}")
            raise
        # What Orca says of the screen written anew. On a busy machine the app can take over a
        # second to handle a key pressed while it lays every word out again, and a key judged
        # before its focus moved would be judged as one that moved nothing.
        session.hear(2.0)
        since = len(check.heard_of)
        check.walk()
        zoom = [
            (stop, said)
            for stop, said in check.heard_of[since:]
            if stop.role == "slider" and "Ctrl 0" in plain(stop.description)
        ]
        if not zoom:
            check.fault("no key came to the Zoom slider")
        for stop, said in zoom[:1]:
            session.note(f"    the Zoom slider: {said!r}")
    finally:
        world.prefer(language=None)
    session.until(
        "Settings in English",
        lambda: not any(RIGHT_TO_LEFT in name for name in session.names("page tab")),
        40,
    )
    session.hear(2.0)
    check.dismiss()
    back = session.stop()
    if back is None or not back.name.startswith("Settings"):
        check.fault(f"closed, it gave focus back to {back}, not to 'Settings'")


def to_message(check: Check, words_of_it: str) -> str:
    """Goes to the message whose name has `words_of_it`, by the keys a person would, and gives its
    name."""
    check.reach("Message", role="entry")
    check.reach("", "Shift+Tab", "article")
    check.heard(check.session.press("End"))
    for _ in range(len(check.world.posted)):
        if words_of_it in check.session.stop().name:
            return check.session.stop().name
        check.heard(check.session.press("Up"))
    raise LookupError(f"Up never reached the message {words_of_it!r}")


def back_on(check: Check, name: str, closed: str) -> None:
    stop = check.session.stop()
    if stop is None or stop.name != name:
        check.fault(f"closing {closed} left focus on {stop}, not on the message it was opened from")


def thread(check: Check) -> None:
    open_channel(check, check.world.channel)
    for _ in range(2):
        name = to_message(check, "Who brings the soup")
        check.activate("1 reply")
        check.session.until("the thread", lambda: check.session.finds("Close thread", "button"))
        check.walk()
        check.activate("Close thread")
        back_on(check, name, "its thread")


def message_menu(check: Check) -> None:
    open_channel(check, check.world.channel)
    name = to_message(check, "We shipped it")
    for _ in range(2):
        check.heard(check.session.press("Shift+F10"))
        check.arrows(check.session.stop())
        check.dismiss()
        back_on(check, name, "its menu")
    check.heard(check.session.press("Shift+F10"))
    check.activate("Delete", key="Down")
    check.walk()
    check.dismiss()
    back_on(check, name, "the question its menu asked")


def direct_messages(check: Check) -> None:
    for _ in range(2):
        check.activate("Direct messages", "link")
        check.walk()
        check.activate(check.world.other, "link")
        check.session.until("the DM", lambda: check.session.finds(check.world.other, "heading"))
        to_message(check, check.world.conversation)
        check.walk()
        check.activate("Aspen Grove", "link")


def personal(name: str, *through: str) -> Callable[[Check], None]:
    """The page the link `name` opens, reached through the pages of the links `through` opens,
    gone through, left, and gone through again."""

    def screen(check: Check) -> None:
        for _ in range(2):
            for link in (*through, name):
                check.activate(link, "link")
            check.session.until(name, lambda: check.session.finds(name, "heading"))
            check.walk()
            check.activate("Aspen Grove", "link")

    return screen


SCREENS: dict[str, Callable[[Check], None]] = {
    "signing_in": signing_in,
    "channel": channel,
    "messages": messages,
    "thread": thread,
    "message_menu": message_menu,
    "direct_messages": direct_messages,
    "activity": personal("Activity"),
    "saved": personal("Saved messages", "Activity"),
    "settings": opened_from_the_channel("Settings"),
    "settings_right_to_left": settings_right_to_left,
    "add_community": opened_from_the_channel("Create or join a community"),
    "invite": opened_from_the_channel("Invite people"),
    "community_settings": opened_from_the_channel("Community settings"),
    "status": menu_from_the_channel("Change your status"),
    "profile": opened_from_the_channel("Edit profile"),
    "search": opened_from_the_channel("Search messages"),
    "member_picker": member_picker,
    "pins": opened_from_the_channel("Pinned messages"),
    "poll": opened_from_the_channel("Create a new poll"),
    "schedule": opened_from_the_channel("Schedule message"),
    "emoji": emoji_keyboard,
    "person": opened_from_the_channel("Show profile of"),
}


def inside(app: Path, screens: list[str]) -> int:
    session = session_module.Session(app)
    world = json.loads((sandbox.RUN / "world.json").read_text())
    world["posted"] = [people.Posted(**posted) for posted in world["posted"]]
    check = Check(session, people.World(**world))
    try:
        for name, screen in SCREENS.items():
            # Everything is behind signing in.
            if screens and name not in screens and screen is not signing_in:
                continue
            check.screen = name
            session.note(f"== {name}")
            began, faults = time.monotonic(), len(check.faults)
            try:
                screen(check)
            except (LookupError, TimeoutError) as error:
                check.fault(str(error))
                # What the screen left open is closed, so the next starts where the others do.
                for _ in range(3):
                    if not session.in_dialog():
                        break
                    session.step("Escape")
            for warning in sorted(set(session.warnings)):
                check.fault(f"libatspi refused what the app sent: {warning}")
            session.warnings.clear()
            found = len(check.faults) - faults
            print(f"{name}: {found or 'no'} faults, {time.monotonic() - began:.0f} s", flush=True)
    finally:
        session.close()
    for fault in check.faults:
        print(fault)
    return 1 if check.faults else 0


if __name__ == "__main__":
    if INSIDE in sys.argv:
        import session as session_module

        sys.exit(inside(Path(sys.argv[2]), sys.argv[3:]))
    sys.exit(main())
