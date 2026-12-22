#!/usr/bin/env python3
"""Checks the desktop app's place on a Linux desktop: its tray icon and menu, hiding in the tray
when its window closes, a second launch handing its link to the one running, the sounds of a
message and of a deployment lost and found on the speaker chosen for notifications, opening at
sign-in, and quitting.

    python3 client/gpui/desktop/linux/shell/check.py <origin> <directory> [--app PATH]

`<origin>` is a deployment on loopback that lets anyone register, which it registers two people on;
`<directory>` takes `transcript.txt`, what each screen did, and each program's log; and the app is
a build that signs in over plain HTTP (`cargo build --release -p aspen-desktop --features
loopback-http`), `target/release/aspen-desktop` unless `--app` names another.

The desktop is one of its own, in a sandbox (`nested/sandbox.py`): KWin with no screen, on a D-Bus
session of its own, where the check is the panel (a StatusNotifierWatcher, which the tray icon
registers with, `services.py`), the notification server, and a PipeWire whose two speakers are null
sinks it records (`sound.py`), each sound named by the recording of the app's it is. The app signs
in through a relay the check can cut (`proxy.py`). Nothing reaches the desktop it is started from:
no window, no tray icon, no notification, no key, no sound. It reads which windows KWin shows
through KWin's scripts (`windows.py`), and signs in by keys, going by where AT-SPI says focus is.

The screens (`SCREENS`) run in their order, each on what the one before left, and each fails when
the behaviour it is named for is missing:

- `starting`: signing in, by keys, plays nothing, the first connection being no reconnection.
- `tray`: a panel that starts after the app shows its icon, in the sizes a panel picks from, named
  in the app's language, whose menu says Hide Aspen and Quit Aspen.
- `closing`: closing the window hides it, the app running on, and says so once by a notification;
  the icon, and the menu's Show and Hide, show and hide it.
- `second_launch`: launching the app again with an `aspen://app/…` link hands the link to the
  running one, which shows its window and opens the channel linked, and the launch ends.
- `chime`: a message that tells, while the window is hidden, plays the chime on the speaker chosen
  for notifications and not on the system's default, where voice chat plays.
- `connection`: the deployment lost and found again at once plays nothing; lost past the grace it
  plays disconnected, and found again, reconnected, on the same speaker.
- `open_at_sign_in`: Settings writes the XDG autostart entry and removes it, and reads back one the
  app did not write.
- `quitting`: the menu's Quit Aspen ends the app, and its tray icon goes.
- `started_at_sign_in`: the app started as its autostart entry starts it keeps its window hidden,
  and the icon shows it.
- `window_icon`: the window gives KWin its icon, the canopy mark's 128 px export, over
  xdg-toplevel-icon-v1, and gives it again each time it shows, as the app's Wayland requests say
  (`WAYLAND_DEBUG`, on the launch `started_at_sign_in` made).
- `terminated`: SIGTERM, as the session's end sends, ends it cleanly.

What it needs is in `NEEDS`. Where something is missing it says what, and exits 0 having checked
nothing, unless `ASPEN_SHELL_REQUIRED` is set, which makes that a failure.
"""

from __future__ import annotations

import argparse
import contextlib
import dataclasses
import importlib.util
import json
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import time
import urllib.parse
import warnings
from collections.abc import Callable
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "nested")]
import people  # noqa: E402
import sandbox  # noqa: E402

REQUIRED_VARIABLE = "ASPEN_SHELL_REQUIRED"
INSIDE = "--inside"
# The app's id on the desktop (`APP_ID` in `desktop/src/main.rs`): its Wayland app id, its tray
# item's id, and its autostart entry's name.
APP_ID = "aspen-gpui"
CATALOGUE = Path("client/packages/app/src/i18n/locales/en.json")
SOUNDS = Path("client/packages/app/src/features/notifications/sounds/aspen-sound-effects-pack")
# How long the event stream may be lost before it is heard (`DISCONNECTED_GRACE` in
# `core/src/notifications.rs`).
GRACE = 5.0
MENDED_AT_ONCE = 0.2

NEEDS: dict[str, Callable[[], bool]] = {
    "bubblewrap (bwrap)": lambda: shutil.which("bwrap") is not None,
    "D-Bus (dbus-run-session)": lambda: shutil.which("dbus-run-session") is not None,
    "KWin 6 (kwin_wayland)": lambda: shutil.which("kwin_wayland") is not None,
    "libei": lambda: _library("libei.so.1"),
    "AT-SPI (at-spi-bus-launcher)": lambda: sandbox.bus_launcher() is not None,
    "Python's dbus and gi modules": lambda: all(
        importlib.util.find_spec(module) for module in ("dbus", "gi")
    ),
    "PipeWire (pipewire, pipewire-pulse)": lambda: all(
        shutil.which(program) for program in ("pipewire", "pipewire-pulse")
    ),
    "WirePlumber": lambda: shutil.which("wireplumber") is not None,
    "PulseAudio's tools (pactl, parecord)": lambda: all(
        shutil.which(program) for program in ("pactl", "parecord")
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
    # A channel the app does not open by itself, which the link a second launch carries opens.
    linked: str
    linked_id: str
    # A session of the other person, who sends the message that tells.
    other: str
    dm: str
    catalogue: str
    sounds: str


def make(origin: str, repository: Path) -> World:
    """`Maya Reed`, whom the app signs in as, and `Tomas Bell`, with a community of two channels
    and a DM between them."""
    tag = str(time.time_ns())[-10:-3]
    earned = people.device(origin)
    maya = people.Person(origin, earned, f"maya{tag}", "Maya Reed")
    tomas = people.Person(origin, earned, f"tomas{tag}", "Tomas Bell")
    community = maya.call("POST", "/communities", {"name": "Aspen Grove"})
    here = f"/communities/{community['id']}"
    invite = maya.call("POST", f"{here}/invites", {})
    tomas.call("PUT", f"{here}/members/@me", {"inviteCode": invite["code"]})
    channels = {}
    for place, name in enumerate(("kinds", "news")):
        body = {"community": community["id"], "name": name, "sortIndex": place + 1, "ty": "text"}
        channels[name] = maya.call("POST", "/channels", body)["id"]
    dm = maya.call("POST", "/users/@me/dms", {"recipients": [tomas.id]})["id"]
    tomas.post(dm, "Hello from the DM")
    return World(
        origin,
        maya.name,
        people.PASSWORD,
        community["id"],
        "news",
        channels["news"],
        tomas.token,
        dm,
        str(repository / CATALOGUE),
        str(repository / SOUNDS),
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
    inside = [sys.executable, str(sandbox.LINUX / "shell" / "check.py"), INSIDE, str(app)]
    # The app finds its helpers beside it, and its fonts in the repository it was built in.
    built_in = next((at for at in app.parents if (at / ".git").exists()), repository)
    binds = sorted({repository, built_in, app.parent})
    command = sandbox.command(run, binds, inside, sound=True)
    status = subprocess.run(command, stdin=subprocess.DEVNULL).returncode
    print(f"{time.monotonic() - began:.0f} s; the transcript is {run / 'transcript.txt'}")
    return status


class Check:
    """The app on a desktop the check is the panel, the notification server, and the speakers of,
    with what the screens found wrong."""

    def __init__(self, app: Path, world: World):
        import dbus.mainloop.glib

        # The services answer on GLib's main loop, which the desktop runs while it waits.
        dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
        from desktop import Desktop
        from proxy import Proxy
        from services import Answers, Notifications
        from sound import Sound, read_recordings
        from windows import Windows

        self.world = world
        self.strings = json.loads(Path(world.catalogue).read_text())["desktopBackground"]
        self.recordings = read_recordings(Path(world.sounds))
        address = urllib.parse.urlsplit(world.origin)
        # What the app signs in through, which `connection` cuts.
        self.proxy = Proxy((address.hostname, address.port))
        self.faults: list[str] = []
        self.screen = ""
        self.desktop = Desktop(app, "aspen-shell-check")
        self.sound = Sound(self.desktop)
        self.notifications = Notifications(self.desktop.bus)
        self.windows = Windows(self.desktop, Answers(self.desktop.bus), APP_ID)
        self.watcher = None
        self._accessible()
        self._speakers_chosen()

    def _accessible(self) -> None:
        """Turns on the app's accessibility tree, as a screen reader starting does, so where focus
        is can be read."""
        import dbus

        bus = self.desktop.bus.get_object("org.a11y.Bus", "/org/a11y/bus")
        dbus.Interface(bus, "org.freedesktop.DBus.Properties").Set(
            "org.a11y.Status", "IsEnabled", dbus.Boolean(True)
        )
        self.desktop.follow_focus()

    def _speakers_chosen(self) -> None:
        """Chooses the notifications' speaker of the two, as Settings' Voice and video keeps it
        (`audio.notificationOutput` in the install's `storage.json`), voice chat's being the
        system's default."""
        from sound import NOTIFICATIONS

        self.desktop.profile.mkdir(parents=True, exist_ok=True)
        chosen = json.dumps({"id": NOTIFICATIONS, "label": NOTIFICATIONS})
        kept = {"aspen.preference.audio.notificationOutput": chosen}
        (self.desktop.profile / "storage.json").write_text(json.dumps(kept))

    def fault(self, what: str) -> None:
        self.faults.append(f"{self.screen}: {what}")
        self.desktop.note(f"    FAULT {what}")

    def note(self, line: str) -> None:
        self.desktop.note(f"    {line}")

    def shown(self) -> bool:
        """Whether KWin shows the app's window; fails on more than one."""
        windows = self.windows.shown()
        if len(windows) > 1:
            self.fault(f"the app shows {len(windows)} windows: {windows}")
        return bool(windows)

    def showing(self, shown: bool, after: str, within: float = 10) -> bool:
        """Waits for the window to be `shown`, or hidden, and fails where it is not by `within`
        seconds `after` something."""
        end = time.monotonic() + within
        while self.shown() != shown:
            if time.monotonic() > end:
                self.fault(f"{after}, the window is {'still hidden' if shown else 'still shown'}")
                return False
            self.desktop.listen(0.1)
        return True

    def stays_hidden(self, after: str, seconds: float = 3) -> None:
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if self.shown():
                self.fault(f"{after}, the window showed")
                return
            self.desktop.listen(0.2)

    # The tray, as a panel reads it.

    def item(self):
        """The tray item registered, as a D-Bus object; `LookupError` where none is."""
        if self.watcher is None or not self.watcher.items:
            raise LookupError("no tray item is registered")
        if len(self.watcher.items) > 1:
            self.fault(f"{len(self.watcher.items)} tray items registered: {self.watcher.items}")
        return self.desktop.bus.get_object(self.watcher.items[-1], "/StatusNotifierItem")

    def item_property(self, name: str):
        import dbus

        properties = dbus.Interface(self.item(), "org.freedesktop.DBus.Properties")
        return properties.Get("org.kde.StatusNotifierItem", name)

    def menu(self) -> list[tuple[int, str]]:
        """The tray menu's items, by id and label, a separator labelled `-`."""
        import dbus

        path = self.item_property("Menu")
        menu = self.desktop.bus.get_object(self.item().bus_name, path)
        _, (_, _, children) = dbus.Interface(menu, "com.canonical.dbusmenu").GetLayout(
            0, -1, dbus.Array([], signature="s")
        )
        items = []
        for child in children:
            number, properties, _ = child
            if properties.get("type") == "separator":
                items.append((int(number), "-"))
            elif properties.get("visible", True):
                items.append((int(number), str(properties.get("label", ""))))
        return items

    def labels(self) -> list[str]:
        return [label for _, label in self.menu()]

    def choose(self, label: str) -> None:
        """Clicks the tray menu's item labelled `label`."""
        import dbus

        found = [number for number, said in self.menu() if said == label]
        if not found:
            raise LookupError(f"the tray menu has no {label!r}: {self.labels()}")
        path = self.item_property("Menu")
        menu = self.desktop.bus.get_object(self.item().bus_name, path)
        dbus.Interface(menu, "com.canonical.dbusmenu").Event(
            found[0], "clicked", dbus.String("", variant_level=1), dbus.UInt32(0)
        )
        self.note(f"chose {label!r} in the tray menu")

    def activate(self) -> None:
        """Clicks the tray icon."""
        import dbus

        dbus.Interface(self.item(), "org.kde.StatusNotifierItem").Activate(0, 0)
        self.note("clicked the tray icon")

    def close(self) -> None:
        """Closes the window, as its title bar's close button does."""
        if self.windows.close() != 1:
            raise LookupError("KWin had no window of the app's to close")
        self.note("closed the window")

    # Keys and the accessibility tree, for signing in and for Settings.

    def reach(self, name: str, role: str | None = None, key: str = "Tab") -> None:
        """Presses `key` until focus is on a control whose name begins with `name`."""
        passed: list[str] = []
        for _ in range(60):
            node = self.desktop.focused()
            if node is not None:
                said = f"{node.get_role_name()} {node.get_name()!r}"
                if (node.get_name() or "").startswith(name) and role in (
                    None,
                    node.get_role_name(),
                ):
                    self.note(f"{key} came to {said}")
                    return
                passed.append(said)
            self.desktop.step(key)
        raise LookupError(f"{key} never reached {name!r}; it passed {', '.join(passed)}")

    def press(self, key: str) -> None:
        self.desktop.keyboard.press(key)
        self.desktop.listen(0.2)
        self.note(f"pressed {key}, to {self.where()}")

    def type(self, text: str) -> None:
        self.desktop.keyboard.type(text)
        self.desktop.listen(0.2)
        self.note(f"typed {text!r}")

    def where(self) -> str:
        """What focus is on, by role and name."""
        node = self.desktop.focused()
        return "nothing" if node is None else f"{node.get_role_name()} {node.get_name()!r}"

    def click(self, name: str, role: str, within: float = 10):
        """Clicks the control `role` named `name`, in whole or from its start, through AT-SPI, once
        the app has it."""
        end = time.monotonic() + within
        while (node := self.desktop.find(name, role)) is None:
            if time.monotonic() > end:
                raise LookupError(f"the app has no {role} {name!r}")
            self.desktop.listen(0.1)
        # The action's own name, which AT-SPI deprecates for one that follows the language.
        with warnings.catch_warnings():
            warnings.simplefilter("ignore", DeprecationWarning)
            actions = [node.get_action_name(at) for at in range(node.get_n_actions())]
        if "click" not in actions:
            raise LookupError(f"{role} {name!r} takes no click, only {actions}")
        node.do_action(actions.index("click"))
        self.note(f"clicked {role} {name!r}")
        return node


def starting(check: Check) -> None:
    """Launches the app and signs in, by keys, before any panel is there; nothing sounds, the first
    connection being no reconnection."""
    from sound import NOTIFICATIONS, VOICE

    desktop, world = check.desktop, check.world
    recordings = {speaker: check.sound.record(speaker) for speaker in (VOICE, NOTIFICATIONS)}
    desktop.launch()
    desktop.until("the app's window", check.shown, 60)
    desktop.until("the app's first screen", lambda: desktop.focused() is not None, 60)
    check.reach("Yes")
    check.press("Return")
    # No service keeps secrets in the sandbox, so the app asks whether to go on without one.
    check.reach("Continue without saving")
    check.press("Return")
    check.reach("Deployment URL")
    check.type(check.proxy.origin)
    check.press("Return")
    check.reach("Username")
    check.type(world.name)
    check.press("Tab")
    check.type(world.password)
    check.press("Return")
    try:
        desktop.until("the communities", lambda: desktop.finds("Aspen Grove", "link"), 30)
    except TimeoutError:
        check.note(f"focus is on {check.where()}; the headings are {desktop.names('heading')}")
        check.note(f"the labels are {desktop.names('label')[:40]}")
        raise
    desktop.listen(2.0)
    for speaker, recording in recordings.items():
        recording.stop()
        if heard := recording.heard(check.recordings):
            check.fault(f"signing in played {heard} on {speaker}")


def tray(check: Check) -> None:
    from services import Watcher

    # A panel that starts after the app, as at sign-in, shows the icon once it is there.
    check.watcher = Watcher(check.desktop.bus)
    check.desktop.until("the tray item", lambda: bool(check.watcher.items), 10)
    if (identity := str(check.item_property("Id"))) != APP_ID:
        check.fault(f"the tray item is {identity!r}, not {APP_ID!r}")
    tooltip = check.item_property("ToolTip")
    if (said := str(tooltip[2])) != check.strings["tooltip"]:
        check.fault(f"the tray icon's tooltip is {said!r}, not {check.strings['tooltip']!r}")
    sizes = []
    for width, height, data in check.item_property("IconPixmap"):
        sizes.append(int(width))
        if width != height or len(data) != width * height * 4:
            check.fault(f"a tray icon of {width}x{height} has {len(data)} bytes")
        # ARGB, alpha first.
        elif not any(data[at] == 0xFF for at in range(0, len(data), 4)):
            check.fault(f"the {width} px tray icon has no opaque pixel")
    if sizes != [16, 24, 32, 48, 64]:
        check.fault(f"the tray icon comes in sizes {sizes}, not 16, 24, 32, 48, and 64")
    expected = [check.strings["hide"], "-", check.strings["quit"]]
    if (labels := check.labels()) != expected:
        check.fault(f"with the window shown, the tray menu is {labels}, not {expected}")


def closing(check: Check) -> None:
    told = len(check.notifications.notified)
    check.close()
    check.showing(False, "closed")
    if check.desktop.ended("app", 1) is not None:
        raise RuntimeError("closing the window ended the app")
    check.desktop.until("the notice that the app runs on", lambda: check.notifications.notified)
    notices = check.notifications.notified[told:]
    expected = (check.strings["hiddenTitle"], check.strings["hiddenBody"])
    if [(notice.summary, notice.body) for notice in notices] != [expected]:
        check.fault(f"the first hide told {notices}, not one notice saying {expected}")
    if (labels := check.labels())[:1] != [check.strings["show"]]:
        check.fault(f"with the window hidden, the tray menu is {labels}")
    check.activate()
    check.showing(True, "the tray icon was clicked")
    check.close()
    check.showing(False, "closed a second time")
    check.desktop.listen(1.0)
    if len(check.notifications.notified) != told + 1:
        check.fault(f"the second hide told again: {check.notifications.notified[told + 1 :]}")
    check.choose(check.strings["show"])
    check.showing(True, f"{check.strings['show']} was chosen")
    check.choose(check.strings["hide"])
    check.showing(False, f"{check.strings['hide']} was chosen")


def second_launch(check: Check) -> None:
    desktop, world = check.desktop, check.world
    link = f"aspen://app/communities/{world.community}/channels/{world.linked_id}"
    if desktop.finds(world.linked, "heading"):
        raise LookupError(f"#{world.linked} is open before the link to it is")
    desktop.launch(link, name="second")
    ended = desktop.ended("second", 15)
    if ended is None:
        check.fault("a second launch ran on beside the first")
        check.desktop.children["second"].terminate()
        check.desktop.ended("second")
    elif ended != 0:
        check.fault(f"a second launch ended with {ended}")
    if check.showing(True, "a second launch"):
        desktop.until(
            f"#{world.linked} the link opened", lambda: desktop.finds(world.linked, "heading")
        )


def chime(check: Check) -> None:
    from sound import NOTIFICATIONS, VOICE

    # Hidden, as the window is while the app runs in the tray.
    if check.shown():
        check.close()
        check.showing(False, "closed")
    recordings = {speaker: check.sound.record(speaker) for speaker in (VOICE, NOTIFICATIONS)}
    told = len(check.notifications.notified)
    headers = {"Content-Type": "application/json", "Authorization": f"Bearer {check.world.other}"}
    body = json.dumps({"content": "Are you there?", "attachments": []}).encode()
    sent = f"{check.world.origin}{people.API}/channels/{check.world.dm}/messages"
    people.send(sent, "POST", body, headers)
    check.note("Tomas Bell sent a DM")
    notified = recordings[NOTIFICATIONS]
    with contextlib.suppress(TimeoutError):
        check.desktop.until("the chime", lambda: notified.heard(check.recordings), 15)
    # What else plays, the chime's tail on another speaker among it.
    check.desktop.listen(1.5)
    heard = {}
    for speaker, recording in recordings.items():
        recording.stop()
        heard[speaker] = recording.heard(check.recordings)
    check.note(f"heard {heard}; told {check.notifications.notified[told:]}")
    if heard[NOTIFICATIONS] != ["chime"]:
        check.fault(
            f"{NOTIFICATIONS}, the speaker chosen for notifications, played "
            f"{heard[NOTIFICATIONS]}, not the chime"
        )
    if heard[VOICE]:
        check.fault(f"{VOICE}, the default, played {heard[VOICE]}")


def connection(check: Check) -> None:
    """The deployment lost within the grace, which is not heard, then past it, which is, and found
    again, which is heard only after that."""
    from sound import NOTIFICATIONS, VOICE

    recordings = {speaker: check.sound.record(speaker) for speaker in (VOICE, NOTIFICATIONS)}
    notified = recordings[NOTIFICATIONS]
    check.proxy.cut()
    check.note("cut the way to the deployment")
    # The app tries again within a second, then within two (`reconnect_delay`), so a way mended at
    # once is found again well within the grace.
    check.desktop.listen(MENDED_AT_ONCE)
    check.proxy.mend()
    check.note("mended it at once")
    check.desktop.listen(GRACE * 2)
    if heard := notified.heard(check.recordings):
        check.fault(f"a deployment lost within the grace played {heard}")
    check.proxy.cut()
    cut = time.monotonic()
    check.note("cut the way to the deployment")
    with contextlib.suppress(TimeoutError):
        check.desktop.until("the deployment lost", lambda: notified.heard(check.recordings), 20)
    check.note(f"heard {notified.heard(check.recordings)} {time.monotonic() - cut:.1f} s after")
    check.proxy.mend()
    mended = time.monotonic()
    check.note("mended it")
    with contextlib.suppress(TimeoutError):
        check.desktop.until(
            "the deployment back", lambda: len(notified.heard(check.recordings)) > 1, 60
        )
    check.note(f"heard {notified.heard(check.recordings)} {time.monotonic() - mended:.1f} s after")
    since = [f"{at - mended:.1f}" for at in check.proxy.accepted if at > mended]
    check.note(f"the app connected through it again {', '.join(since) or 'never'} s after")
    check.desktop.listen(1.5)
    heard = {}
    for speaker, recording in recordings.items():
        recording.stop()
        heard[speaker] = recording.heard(check.recordings)
    check.note(f"heard {heard}")
    if heard[NOTIFICATIONS] != ["disconnected", "reconnected"]:
        check.fault(
            f"losing the deployment and finding it again played {heard[NOTIFICATIONS]} on "
            f"{NOTIFICATIONS}, not disconnected and then reconnected"
        )
    if heard[VOICE]:
        check.fault(f"{VOICE}, the default, played {heard[VOICE]}")


def autostart_entry() -> Path:
    return Path(os.environ["XDG_CONFIG_HOME"]) / "autostart" / f"{APP_ID}.desktop"


def checked(node) -> bool:
    from gi.repository import Atspi

    states = node.get_state_set()
    return states.contains(Atspi.StateType.CHECKED) or states.contains(Atspi.StateType.PRESSED)


def desktop_settings(check: Check) -> None:
    """Opens Settings at its Desktop app tab."""
    check.click("Settings", "button")
    desktop = check.desktop
    desktop.until("Settings", lambda: desktop.finds(check.strings["settings"], "page tab"))
    check.click(check.strings["settings"], "page tab")
    desktop.until("the Desktop app tab", lambda: open_at_sign_in_choice(check) is not None)


def open_at_sign_in_choice(check: Check):
    label = check.strings["openAtLogin"]
    for role in ("check box", "toggle button", "switch"):
        if (node := check.desktop.find(label, role)) is not None:
            return node
    return None


def close_settings(check: Check) -> None:
    check.click("Close", "button")
    check.desktop.until("Settings closed", lambda: not check.desktop.in_dialog())


def open_at_sign_in(check: Check) -> None:
    entry = autostart_entry()
    check.activate()
    check.showing(True, "the tray icon was clicked")
    desktop_settings(check)
    choice = open_at_sign_in_choice(check)
    if checked(choice):
        check.fault("Settings says the app opens at sign-in before it was chosen")
    check.click(check.strings["openAtLogin"], choice.get_role_name())
    check.desktop.until("the autostart entry", entry.exists, 5)
    written = entry.read_text()
    check.note(f"the autostart entry:\n{written}")
    check.desktop.until("the choice ticked", lambda: checked(open_at_sign_in_choice(check)), 5)
    check.click(check.strings["openAtLogin"], choice.get_role_name())
    check.desktop.until("the autostart entry gone", lambda: not entry.exists(), 5)
    close_settings(check)
    # One the reader made through the desktop's own settings, or a sync of their home, reads as
    # chosen.
    entry.write_text(written)
    desktop_settings(check)
    if not checked(open_at_sign_in_choice(check)):
        check.fault("Settings does not read back an autostart entry it did not write")
    close_settings(check)


def quitting(check: Check) -> None:
    check.choose(check.strings["quit"])
    if (ended := check.desktop.ended("app", 10)) is None:
        raise RuntimeError(f"{check.strings['quit']} left the app running")
    if ended != 0:
        check.fault(f"{check.strings['quit']} ended the app with {ended}")
    with contextlib.suppress(TimeoutError):
        check.desktop.until("the tray icon gone", lambda: not check.watcher.items, 5)
    if check.watcher.items:
        check.fault(f"the tray icon stayed after {check.strings['quit']}: {check.watcher.items}")


def started_at_sign_in(check: Check) -> None:
    """Starts the app as the session starts what its autostart entry names."""
    entry = autostart_entry()
    command = next(
        line.removeprefix("Exec=") for line in entry.read_text().splitlines()
        if line.startswith("Exec=")
    )
    # A string value's escapes, then the Desktop Entry Specification's quoting, which is a
    # shell's for what the entry holds.
    arguments = shlex.split(command.replace("\\\\", "\\"))
    if Path(arguments[0]) != check.desktop.app:
        check.fault(f"the autostart entry starts {arguments[0]}, not {check.desktop.app}")
    # Each Wayland request the app makes is written to its log, which `window_icon` reads.
    check.desktop.launch(*arguments[1:], WAYLAND_DEBUG="client")
    check.desktop.until("the tray item", lambda: bool(check.watcher.items), 30)
    check.stays_hidden("started at sign-in")
    check.activate()
    check.showing(True, "the tray icon was clicked")


# A request as libwayland writes it under `WAYLAND_DEBUG`: `[time] {queue} -> interface#id.
# request(arguments)`, with `@` for `#` before libwayland 1.22.
REQUEST = re.compile(
    r" -> (?P<interface>\w+)[#@](?P<id>\d+)\.(?P<request>\w+)\((?P<arguments>.*)\)$"
)
# The icon the window carries (`window_icon` in `desktop/src/main.rs`): 128 px square, its rows
# 4 bytes a pixel, in `wl_shm`'s ARGB8888 (format 0).
ICON_SIDE, ARGB8888 = 128, "0"


def requests(interface: str, request: str) -> list[list[str]]:
    """The arguments of each `interface.request` the app has made since `started_at_sign_in`
    launched it, in order."""
    made = []
    for line in (sandbox.RUN / "log" / "app.log").read_text(errors="replace").splitlines():
        found = REQUEST.search(line)
        if found and (found["interface"], found["request"]) == (interface, request):
            made.append([argument.strip() for argument in found["arguments"].split(",")])
    return made


def window_icon(check: Check) -> None:
    bound = [
        arguments for arguments in requests("wl_registry", "bind")
        if '"xdg_toplevel_icon_manager_v1"' in arguments
    ]
    if not bound:
        raise LookupError("the app bound no xdg_toplevel_icon_manager_v1, which KWin offers")
    pixels = [
        arguments for arguments in requests("wl_shm_pool", "create_buffer")
        if arguments[2:] == [str(ICON_SIDE), str(ICON_SIDE), str(ICON_SIDE * 4), ARGB8888]
    ]
    if not pixels:
        check.fault(f"the app made no {ICON_SIDE} px ARGB8888 buffer for an icon")
    added = requests("xdg_toplevel_icon_v1", "add_buffer")
    if not any(arguments[1] == "1" for arguments in added):
        check.fault(f"the app added no buffer to an icon at scale 1: {added}")

    def given() -> int:
        return sum(
            arguments[1] != "nil"
            for arguments in requests("xdg_toplevel_icon_manager_v1", "set_icon")
        )

    before = given()
    if before == 0:
        check.fault("the app gave its window no icon")
    check.close()
    check.showing(False, "the window was closed")
    check.activate()
    if check.showing(True, "the tray icon was clicked"):
        again = given()
        check.note(f"the icon was given {before} times before the window hid, {again} after")
        if again <= before:
            check.fault("the window showed again without its icon given again")


def terminated(check: Check) -> None:
    check.desktop.children["app"].send_signal(signal.SIGTERM)
    if (ended := check.desktop.ended("app", 10)) is None:
        raise RuntimeError("SIGTERM left the app running")
    if ended != 0:
        check.fault(f"SIGTERM ended the app with {ended}, not as it quits")


SCREENS: dict[str, Callable[[Check], None]] = {
    "starting": starting,
    "tray": tray,
    "closing": closing,
    "second_launch": second_launch,
    "chime": chime,
    "connection": connection,
    "open_at_sign_in": open_at_sign_in,
    "quitting": quitting,
    "started_at_sign_in": started_at_sign_in,
    "window_icon": window_icon,
    "terminated": terminated,
}


def inside(app: Path) -> int:
    import dbus

    world = World(**json.loads((sandbox.RUN / "world.json").read_text()))
    check = Check(app, world)
    try:
        for name, screen in SCREENS.items():
            check.screen = name
            check.desktop.note(f"== {name}")
            began, faults = time.monotonic(), len(check.faults)
            try:
                screen(check)
            except (LookupError, TimeoutError, RuntimeError, dbus.DBusException) as error:
                check.fault(str(error))
                # Each screen goes on from what the one before left.
                print(f"{name}: failed, so the screens after it are not checked", flush=True)
                break
            found = len(check.faults) - faults
            print(f"{name}: {found or 'no'} faults, {time.monotonic() - began:.0f} s", flush=True)
    finally:
        check.desktop.close()
    for fault in check.faults:
        print(fault)
    return 1 if check.faults else 0


if __name__ == "__main__":
    if INSIDE in sys.argv:
        sys.exit(inside(Path(sys.argv[2])))
    sys.exit(main())
