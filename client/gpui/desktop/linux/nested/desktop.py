"""A desktop inside `sandbox.py`: a compositor with no screen (`kwin_wayland --virtual`) on the
sandbox's own bus, a keyboard only it hears, and the app, with where focus is in it as AT-SPI says.
The Orca check (`orca/session.py`) and the shell check (`shell/check.py`) each build on it."""

from __future__ import annotations

import contextlib
import os
import subprocess
import time
from collections.abc import Callable, Iterator
from pathlib import Path

import dbus
import gi
from keyboard import Keyboard
from sandbox import RUN, RUNTIME, WAYLAND_DISPLAY

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib  # noqa: E402

# Where X servers' sockets are, the sandbox's own.
X11_SOCKETS = Path("/tmp/.X11-unix")
# How long a program the check starts is given to end once asked to.
ENDS_WITHIN = 5.0


def path_of(node: Atspi.Accessible) -> str:
    """Where `node` is, which names it among every program's."""
    return f"{node.app.bus_name}{node.path}" if node.app else str(node.path)


class Desktop:
    def __init__(self, app: Path, client: str, xwayland: bool = False):
        """Starts the compositor and its keyboard, which KWin knows as `client`, for `app`; with
        `xwayland`, its X server too, for an app started in `x11_environment`."""
        if Path.cwd() != RUN or os.path.exists("/run/user"):
            raise RuntimeError("a desktop runs in the sandbox alone")
        self.app = app
        # What the check started and expects to keep running, by name.
        self.children: dict[str, subprocess.Popen] = {}
        self.focus: Atspi.Accessible | None = None
        (RUN / "log").mkdir(exist_ok=True)
        if xwayland:
            # Where KWin makes its X sockets, which it listens on only where it finds this.
            X11_SOCKETS.mkdir(mode=0o1777, exist_ok=True)
            X11_SOCKETS.chmod(0o1777)
        # A line at a time, so a run cut short leaves what it did.
        self.transcript = open(RUN / "transcript.txt", "w", buffering=1)  # noqa: SIM115
        self.start(
            "kwin",
            *("kwin_wayland", "--virtual", "--no-lockscreen", "--no-global-shortcuts"),
            *("--socket", WAYLAND_DISPLAY, "--width", "1280", "--height", "900"),
            *(("--xwayland",) if xwayland else ()),
        )
        self.until("the compositor's socket", (RUNTIME / WAYLAND_DISPLAY).exists)
        self.bus = dbus.SessionBus()
        manager = "org.freedesktop.a11y.Manager"
        self.until("the compositor on the bus", lambda: self.bus.name_has_owner(manager))
        self.keyboard = Keyboard(self.bus, client)

    def x11_environment(self) -> dict[str, str]:
        """What an app is started with to take the compositor's Xwayland: its display, and no
        Wayland display, which GPUI would take first. KWin listens for X clients from its start,
        in the sandbox's own `/tmp`, on the first display free in the network's abstract sockets
        too, which the sandbox shares, and on the next for its own first connection."""
        numbers = sorted(int(socket.name[1:]) for socket in X11_SOCKETS.glob("X*"))
        if not numbers:
            raise RuntimeError("KWin made no X socket; it was started without Xwayland")
        return {"DISPLAY": f":{numbers[0]}", "WAYLAND_DISPLAY": ""}

    def follow_focus(self) -> None:
        """Starts reading the app's tree, and hearing where focus goes in it."""
        Atspi.init()
        # What libatspi warns of is what the app sent that it could not take: a node it was not
        # told of, which a screen reader never says, is one.
        self.warnings: list[str] = []
        GLib.log_set_handler(
            "atspi",
            GLib.LogLevelFlags.LEVEL_WARNING | GLib.LogLevelFlags.LEVEL_CRITICAL,
            lambda _domain, _level, message, _data: self.warnings.append(message),
            None,
        )
        Atspi.set_timeout(5_000, 15_000)
        self.listener = Atspi.EventListener.new(self._focus_changed)
        self.listener.register("object:state-changed:focused")

    def start(self, name: str, *command: str, **environment: str) -> subprocess.Popen:
        """Starts `command` as `name`, whose output goes to the end of `log/<name>.log`, and which
        the check fails on ending until [`ended`] is asked of it."""
        with open(RUN / "log" / f"{name}.log", "a") as log:
            child = subprocess.Popen(
                command,
                stdout=log,
                stderr=subprocess.STDOUT,
                stdin=subprocess.DEVNULL,
                env={**os.environ, **environment},
            )
        self.children[name] = child
        return child

    def launch(self, *arguments: str, name: str = "app", **environment: str) -> subprocess.Popen:
        return self.start(
            name,
            str(self.app),
            *arguments,
            ASPEN_DESKTOP_USER_DATA=str(self.profile),
            RUST_BACKTRACE="1",
            # zbus writes a line for every call a screen reader makes, hundreds of megabytes a run.
            RUST_LOG="info,zbus=warn,tracing::span=warn",
            **environment,
        )

    @property
    def profile(self) -> Path:
        """The app's data directory."""
        return RUN / "home" / "profile"

    def ended(self, name: str, within: float = ENDS_WITHIN) -> int | None:
        """How `name` ended, waiting up to `within` seconds for it; `None` where it still runs.
        Once it has ended the check no longer fails on its ending."""
        child = self.children[name]
        end = time.monotonic() + within
        while child.poll() is None and time.monotonic() < end:
            self.listen(0.05)
        if child.returncode is not None:
            del self.children[name]
        return child.returncode

    def until(self, what: str, ready: Callable[[], bool], limit: float = 20) -> None:
        end = time.monotonic() + limit
        while True:
            self.alive()
            with contextlib.suppress(dbus.DBusException):
                if ready():
                    return
            if time.monotonic() > end:
                raise TimeoutError(f"{what} never came")
            self.listen(0.05)

    def alive(self) -> None:
        for name, child in self.children.items():
            if child.poll() is not None:
                raise RuntimeError(f"{name} ended with {child.returncode}; see log/{name}.log")

    def listen(self, seconds: float) -> None:
        """Hears the bus's and AT-SPI's events for `seconds`."""
        end = time.monotonic() + seconds
        context = GLib.MainContext.default()
        while context.iteration(False) or time.monotonic() < end:
            if not context.pending():
                time.sleep(0.005)

    def _focus_changed(self, event: Atspi.Event) -> None:
        if event.detail1:
            self.focus = event.source

    def note(self, line: str) -> None:
        self.transcript.write(f"{line}\n")

    def step(self, key: str) -> bool:
        """Presses `key` on the way somewhere, waiting for focus to move. False where it did not
        move."""
        before = self.stop()
        self.keyboard.press(key)
        end = time.monotonic() + 0.3
        while (now := self.stop()) == before and time.monotonic() < end:
            self.listen(0.01)
        return now is not None and now != before

    def stop(self) -> object | None:
        """What focus is on, as this desktop tells one stop from another: here by `path_of`."""
        node = self.focused()
        return path_of(node) if node is not None else None

    def focused(self) -> Atspi.Accessible | None:
        """What focus is on. An event says what it moved to; the tree is walked where that is gone,
        or no longer focused, so a move nothing announced is seen too."""
        if self.focus is not None:
            with contextlib.suppress(GLib.Error):
                self.focus.clear_cache_single()
                if self._focused(self.focus):
                    return self.holding(self.focus)
        self.focus = None
        with contextlib.suppress(GLib.Error):
            self.focus = next(self._walk(self._focused), None)
        return self.holding(self.focus) if self.focus else None

    # What keeps focus itself while the arrows go through what it holds, which is then selected.
    HOLDS = ("menu", "list box")

    def holding(self, node: Atspi.Accessible) -> Atspi.Accessible:
        """What a person takes focus to be on, where `node` has it."""
        if node.get_role_name() not in self.HOLDS:
            return node

        def selected(child: Atspi.Accessible) -> bool:
            return child.get_state_set().contains(Atspi.StateType.SELECTED)

        return next((child for child in self._beneath(node) if selected(child)), node)

    def find(self, name: str, role: str) -> Atspi.Accessible | None:
        """The app's `role` whose name begins with `name`, if it has one."""

        def wanted(node: Atspi.Accessible) -> bool:
            return node.get_role_name() == role and (node.get_name() or "").startswith(name)

        return self.first(wanted)

    def first(self, wanted: Callable[[Atspi.Accessible], bool]) -> Atspi.Accessible | None:
        """The app's deepest node that is `wanted`, if it has one."""
        with contextlib.suppress(GLib.Error):
            return next(self._walk(wanted), None)
        return None

    def every(self, wanted: Callable[[Atspi.Accessible], bool]) -> list[Atspi.Accessible]:
        """The app's nodes that are `wanted`, the deepest first."""
        with contextlib.suppress(GLib.Error):
            return list(self._walk(wanted))
        return []

    def finds(self, name: str, role: str) -> bool:
        """Whether the app has a `role` whose name begins with `name`."""
        return self.find(name, role) is not None

    def names(self, role: str) -> list[str]:
        """The names of every `role` the app has."""
        with contextlib.suppress(GLib.Error):
            found = self._walk(lambda node: node.get_role_name() == role)
            return [node.get_name() or "" for node in found]
        return []

    def in_dialog(self) -> bool:
        """Whether a modal dialog is open."""
        return bool(self.modal())

    def modal(self) -> list[str]:
        """What says it is modal, deepest first, by role and name."""
        with contextlib.suppress(GLib.Error):
            modal = self._walk(lambda node: node.get_state_set().contains(Atspi.StateType.MODAL))
            return [f"{node.get_role_name()} {node.get_name()!r}" for node in modal]
        return []

    @staticmethod
    def _focused(node: Atspi.Accessible) -> bool:
        states = node.get_state_set()
        return states.contains(Atspi.StateType.FOCUSED)

    def _walk(self, wanted: Callable[[Atspi.Accessible], bool]) -> Iterator[Atspi.Accessible]:
        """The app's nodes that are `wanted`, the deepest first."""

        desktop = Atspi.get_desktop(0)
        desktop.clear_cache_single()
        for at in range(desktop.get_child_count()):
            app = desktop.get_child_at_index(at)
            if app is not None and app.get_name() == self.app.name:
                yield from filter(wanted, self._beneath(app))

    @classmethod
    def _beneath(cls, node: Atspi.Accessible) -> Iterator[Atspi.Accessible]:
        """What is beneath `node`, and then `node`."""
        node.clear_cache_single()
        for at in range(node.get_child_count()):
            if child := node.get_child_at_index(at):
                yield from cls._beneath(child)
        yield node

    def close(self) -> None:
        for child in reversed(self.children.values()):
            if child.poll() is None:
                child.terminate()
        for child in reversed(self.children.values()):
            try:
                child.wait(ENDS_WITHIN)
            except subprocess.TimeoutExpired:
                child.kill()
