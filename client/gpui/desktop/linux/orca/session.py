"""The app read by Orca, inside `sandbox.py`: a compositor with no screen (`kwin_wayland
--virtual`), Orca speaking to a voice that makes no sound, and the app, with what each key made Orca
say and where focus went."""

from __future__ import annotations

import contextlib
import json
import os
import re
import secrets
import subprocess
import sys
import time
from collections.abc import Callable, Iterator
from dataclasses import dataclass, field
from pathlib import Path

import dbus
import gi
from keyboard import Keyboard
from sandbox import DRIVER, RUN, RUNTIME, WAYLAND_DISPLAY

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib  # noqa: E402

ORCA = "org.gnome.Orca1.Service"

# How long what a key does may take to begin, and how long Orca is quiet once it has said all of it.
# It is asked besides whether it has anything left to handle.
BEGINS_WITHIN = 1.0
QUIET = 0.12
STOPS_WITHIN = 20.0
# How long Orca is given to begin where focus has been seen to move.
LATE = 5.0


def words(text: str) -> list[str]:
    return re.findall(r"\w+", text.casefold())


def lacks(said: str, expected: str) -> list[str]:
    """The words of `expected` that are not in `said`."""
    present = set(words(said))
    return [word for word in words(expected) if word not in present]


@dataclass
class Stop:
    """What focus is on: its role, its name, what describes it, and the text drawn within it that is
    no control's of its own, as AT-SPI has them now."""

    role: str
    name: str
    description: str
    text: list[str]
    path: str

    @classmethod
    def of(cls, node: Atspi.Accessible) -> Stop:
        return cls(
            node.get_role_name() or "",
            node.get_name() or "",
            node.get_description() or "",
            unsaid_text(node),
            path_of(node),
        )

    @property
    def nowhere(self) -> bool:
        """Whether focus is on the window alone, which is to say on nothing in it."""
        return self.role in ("frame", "application", "")

    def __str__(self) -> str:
        return f"{self.role} {self.name!r}"


def path_of(node: Atspi.Accessible) -> str:
    """Where `node` is, which names it among every program's."""
    return f"{node.app.bus_name}{node.path}" if node.app else str(node.path)


def unsaid_text(node: Atspi.Accessible) -> list[str]:
    """What is drawn within `node` that nothing but `node` itself could say: text a control beneath
    it is named or described by is heard on coming to that control."""
    said = [set(words(f"{of.get_name()} {of.get_description()}")) for of in controls(node)]
    return [
        text
        for text in drawn_text(node)
        if not any(said_there.issuperset(words(text)) for said_there in said)
    ]


def controls(node: Atspi.Accessible) -> Iterator[Atspi.Accessible]:
    """The controls beneath `node`."""
    for at in range(node.get_child_count()):
        if child := node.get_child_at_index(at):
            if child.get_state_set().contains(Atspi.StateType.FOCUSABLE):
                yield child
            yield from controls(child)


def drawn_text(node: Atspi.Accessible) -> Iterator[str]:
    """The text beneath `node` that belongs to no control beneath it: a control says its own once it
    has focus."""
    for at in range(node.get_child_count()):
        child = node.get_child_at_index(at)
        if child is None or child.get_state_set().contains(Atspi.StateType.FOCUSABLE):
            continue
        if child.get_role() == Atspi.Role.LABEL:
            yield child.get_name() or ""
        else:
            yield from drawn_text(child)


@dataclass
class Heard:
    """What one key did: what Orca said of it, and what focus is on now."""

    key: str
    said: list[str]
    stop: Stop | None
    moved: bool

    @property
    def text(self) -> str:
        return " / ".join(self.said)


@dataclass
class Session:
    app: Path
    children: list[tuple[str, subprocess.Popen]] = field(default_factory=list)

    def __post_init__(self) -> None:
        if Path.cwd() != RUN or os.path.exists("/run/user"):
            raise RuntimeError("a session runs in the sandbox alone")
        self.secret = secrets.token_hex(8)
        self.speech = RUN / "speech.jsonl"
        self.read = 0
        self.focus: Atspi.Accessible | None = None
        (RUN / "log").mkdir(exist_ok=True)
        # A line at a time, so a run cut short leaves what it heard.
        self.transcript = open(RUN / "transcript.txt", "w", buffering=1)  # noqa: SIM115
        self._silent_voice()
        self._start(
            "kwin",
            *("kwin_wayland", "--virtual", "--no-lockscreen", "--no-global-shortcuts"),
            *("--socket", WAYLAND_DISPLAY, "--width", "1280", "--height", "900"),
        )
        self.until("the compositor's socket", (RUNTIME / WAYLAND_DISPLAY).exists)
        self.bus = dbus.SessionBus()
        manager = "org.freedesktop.a11y.Manager"
        self.until("the compositor on the bus", lambda: self.bus.name_has_owner(manager))
        self.keyboard = Keyboard(self.bus)
        self._start(
            "orca", sys.executable, str(DRIVER / "reader.py"), ORCA_TEST_RPC_SECRET=self.secret
        )
        self.until("Orca on the bus", lambda: self.bus.name_has_owner(ORCA), 30)
        self.until("Orca's voice", self._records_speech, 30)
        Atspi.init()
        # What libatspi warns of is what the app sent that it could not take: a node it was not
        # told of, which Orca never says, is one.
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

    @staticmethod
    def _silent_voice() -> None:
        """Speech dispatcher with its dummy voice alone."""
        config = Path(os.environ["XDG_CONFIG_HOME"]) / "speech-dispatcher"
        (config / "modules").mkdir(parents=True, exist_ok=True)
        (config / "modules" / "dummy.conf").write_text("")
        (config / "speechd.conf").write_text(
            'LogLevel 0\nAddModule "dummy" "sd_dummy" "dummy.conf"\nDefaultModule dummy\n'
        )

    def _start(self, name: str, *command: str, **environment: str) -> None:
        with open(RUN / "log" / f"{name}.log", "w") as log:
            child = subprocess.Popen(
                command,
                stdout=log,
                stderr=subprocess.STDOUT,
                stdin=subprocess.DEVNULL,
                env={**os.environ, **environment},
            )
        self.children.append((name, child))

    def launch(self) -> None:
        self._start(
            "app",
            str(self.app),
            ASPEN_DESKTOP_USER_DATA=str(RUN / "home" / "profile"),
            RUST_BACKTRACE="1",
            # zbus writes a line for every call Orca makes, hundreds of megabytes a run.
            RUST_LOG="info,zbus=warn,tracing::span=warn",
        )

    def until(self, what: str, ready: Callable[[], bool], limit: float = 20) -> None:
        end = time.monotonic() + limit
        while True:
            self._alive()
            with contextlib.suppress(dbus.DBusException):
                if ready():
                    return
            if time.monotonic() > end:
                raise TimeoutError(f"{what} never came")
            self._listen(0.05)

    def _alive(self) -> None:
        for name, child in self.children:
            if child.poll() is not None:
                raise RuntimeError(f"{name} ended with {child.returncode}; see log/{name}.log")

    def _listen(self, seconds: float) -> None:
        """Hears AT-SPI's events for `seconds`."""
        end = time.monotonic() + seconds
        context = GLib.MainContext.default()
        while context.iteration(False) or time.monotonic() < end:
            if not context.pending():
                time.sleep(0.005)

    def _focus_changed(self, event: Atspi.Event) -> None:
        if event.detail1:
            self.focus = event.source

    def _orca(self, module: str) -> dbus.Interface:
        path = f"/org/gnome/Orca1/Service/{module}"
        found = self.bus.get_object(ORCA, path, introspect=False)
        return dbus.Interface(found, f"{ORCA.removesuffix('.Service')}.{module}")

    def _records_speech(self) -> bool:
        presenter = self._orca("SpeechPresenter")
        presenter.SetLogFileForTesting(self.secret, str(self.speech))
        return self.speech.exists()

    def _idle(self) -> bool:
        return bool(self._orca("EventManager").IsIdleForTesting(self.secret, timeout=60))

    def _spoken(self) -> list[str]:
        with open(self.speech, "rb") as log:
            log.seek(self.read)
            lines = log.read()
        whole = lines.rfind(b"\n") + 1
        self.read += whole
        records = [json.loads(line) for line in lines[:whole].splitlines()]
        return [record["text"] for record in records if record["kind"] != "interrupt"]

    def hear(self, begins_within: float = BEGINS_WITHIN) -> list[str]:
        """What Orca has said since it was last asked, once it has nothing left to handle."""
        began = last = time.monotonic()
        said: list[str] = []
        while True:
            self._listen(0.02)
            if spoken := self._spoken():
                said += spoken
                last = time.monotonic()
            now = time.monotonic()
            waited = now - last if said else now - began - begins_within + QUIET
            if waited > QUIET and self._idle():
                # What it said between the two questions.
                if not (spoken := self._spoken()):
                    return said
                said += spoken
                last = now
            if now - began > STOPS_WITHIN:
                raise TimeoutError(f"Orca went on for {STOPS_WITHIN} s: {said}")

    def note(self, line: str) -> None:
        self.transcript.write(f"{line}\n")

    def press(self, key: str, begins_within: float = BEGINS_WITHIN) -> Heard:
        before = self.stop()
        self.keyboard.press(key)
        said = self.hear(begins_within)
        self._alive()
        stop = self.stop()
        moved = (stop and stop.path) != (before and before.path)
        if moved and not said:
            # Focus moved and Orca has not said so yet: a busy machine can hold the app's event.
            said = self.hear(LATE)
        heard = Heard(key, said, stop, moved)
        self.note(f"{key}: {heard.text}  [{stop}]")
        return heard

    def step(self, key: str) -> bool:
        """Presses `key` on the way somewhere, waiting for focus to move and not for what is said.
        False where it did not move."""
        before = self.stop()
        self.keyboard.press(key)
        end = time.monotonic() + 0.3
        while (stop := self.stop()) == before and time.monotonic() < end:
            self._listen(0.01)
        return stop is not None and stop != before

    def type(self, text: str) -> list[str]:
        self.keyboard.type(text)
        said = self.hear()
        self.note(f"typing {text!r}: {' / '.join(said)}")
        return said

    def stop(self) -> Stop | None:
        """What focus is on. An event says what it moved to; the tree is walked where that is gone, or
        no longer focused, so a move nothing announced is seen too."""
        if self.focus is not None:
            with contextlib.suppress(GLib.Error):
                self.focus.clear_cache_single()
                if self._focused(self.focus):
                    return Stop.of(self._at(self.focus))
        self.focus = None
        with contextlib.suppress(GLib.Error):
            self.focus = next(self._walk(self._focused), None)
        return Stop.of(self._at(self.focus)) if self.focus else None

    # What keeps focus itself while the arrows go through what it holds, which is then selected.
    HOLDS = ("menu", "list box")

    def _at(self, node: Atspi.Accessible) -> Atspi.Accessible:
        """What a person takes focus to be on, where `node` has it."""
        if node.get_role_name() not in self.HOLDS:
            return node

        def selected(child: Atspi.Accessible) -> bool:
            return child.get_state_set().contains(Atspi.StateType.SELECTED)

        return next((child for child in self._beneath(node) if selected(child)), node)

    def finds(self, name: str, role: str) -> bool:
        """Whether the app has a `role` whose name begins with `name`."""

        def wanted(node: Atspi.Accessible) -> bool:
            return node.get_role_name() == role and (node.get_name() or "").startswith(name)

        with contextlib.suppress(GLib.Error):
            return next(self._walk(wanted), None) is not None
        return False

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
        """What says it is modal, deepest first."""
        with contextlib.suppress(GLib.Error):
            modal = self._walk(lambda node: node.get_state_set().contains(Atspi.StateType.MODAL))
            return [str(Stop.of(node)) for node in modal]
        return []

    def selected(self) -> bool:
        """Whether what focus is on is selected, as a tab whose panel is shown is."""
        node = self.focus
        return node is not None and node.get_state_set().contains(Atspi.StateType.SELECTED)

    def beside(self) -> list[str]:
        """The text drawn between what focus is on and the text of its name before it, as a slider
        shows its value: none where its name is not drawn before it."""
        node = self.focus
        parent = node.get_parent() if node is not None else None
        if parent is None:
            return []
        name = words(node.get_name() or "")
        before: list[str] = []
        for at in self._beneath_in_order(parent):
            if at == node:
                break
            if at.get_role() == Atspi.Role.LABEL:
                before.append(at.get_name() or "")
        for back, text in enumerate(reversed(before)):
            if words(text) == name:
                return before[len(before) - back :]
        return []

    @classmethod
    def _beneath_in_order(cls, node: Atspi.Accessible) -> Iterator[Atspi.Accessible]:
        """What is beneath `node`, in the order it is read."""
        for at in range(node.get_child_count()):
            if child := node.get_child_at_index(at):
                child.clear_cache_single()
                yield child
                yield from cls._beneath_in_order(child)

    def within(self, path: str) -> bool:
        """Whether focus is on what is at `path`, or on something beneath it."""
        node = self.focus
        while node is not None:
            if path_of(node) == path:
                return True
            node = node.get_parent()
        return False

    def in_a_row(self) -> bool:
        """Whether focus is beneath a row that takes focus itself, whose controls are its own,
        not one of a list of them."""
        node = self.focus.get_parent() if self.focus is not None else None
        while node is not None:
            if node.get_role_name() in ("list item", "article") and node.get_state_set().contains(
                Atspi.StateType.FOCUSABLE
            ):
                return True
            node = node.get_parent()
        return False

    def controls_beneath(self) -> dict[str, str]:
        """The controls beneath what focus is on that the keyboard is owed a way to, by path, as
        `pressable` finds them."""
        found: dict[str, str] = {}
        if self.focus is not None:
            for at in range(self.focus.get_child_count()):
                if child := self.focus.get_child_at_index(at):
                    self._gather(child, found)
        return found

    def parent_role(self) -> str:
        """The role of what holds what focus is on."""
        parent = self.focus.get_parent() if self.focus is not None else None
        return (parent.get_role_name() or "") if parent is not None else ""

    def within_article(self) -> bool:
        """Whether focus is in a message, on it or on something in it."""
        node = self.focus
        while node is not None:
            if node.get_role() == Atspi.Role.ARTICLE:
                return True
            node = node.get_parent()
        return False

    # What a control must be for the keyboard to be owed a way to it.
    REACHED = (Atspi.StateType.FOCUSABLE, Atspi.StateType.SENSITIVE, Atspi.StateType.SHOWING)

    def pressable(self) -> dict[str, str]:
        """Every control on the screen, or in the dialog open over it, that takes focus and a press,
        by its path. What is in a message is left out, a stop only while focus is in the message,
        and so is what an open menu holds, which the arrows go through."""
        found: dict[str, str] = {}

        def is_dialog(node: Atspi.Accessible) -> bool:
            return node.get_state_set().contains(Atspi.StateType.MODAL)

        # The deepest come first, so a dialog over a dialog is found before it.
        over = next(self._walk(is_dialog), None)
        if over is not None:
            self._gather(over, found)
        else:
            for frame in self._walk(lambda node: node.get_role_name() == "frame"):
                self._gather(frame, found)
        return found

    def _gather(self, node: Atspi.Accessible, found: dict[str, str]) -> None:
        """Adds to `found` the controls at and beneath `node`, as `pressable` counts them."""
        node.clear_cache_single()
        if node.get_role_name() in ("article", "menu"):
            return
        states, action = node.get_state_set(), node.get_action_iface()
        offers = action is not None and action.get_n_actions() > 0
        if offers and all(states.contains(state) for state in self.REACHED):
            stop = Stop.of(node)
            found[stop.path] = str(stop)
        for at in range(node.get_child_count()):
            if child := node.get_child_at_index(at):
                self._gather(child, found)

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
        for _, child in reversed(self.children):
            if child.poll() is None:
                child.terminate()
        for _, child in reversed(self.children):
            try:
                child.wait(5)
            except subprocess.TimeoutExpired:
                child.kill()
